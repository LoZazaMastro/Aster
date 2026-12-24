//! Epic cloud saves for games installed by Aster.

use std::{fs, io, path::{Path, PathBuf}};

use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use super::{local, tell, Direction, EpicCloudObservation, Found, Phase, Resolution, SaveCopy, Synced, SyncOutcome, BACKUPS, STATE};
use crate::{epic_manifest::writer, failure::{self, Code}, model::{now, Game}, store::AppState};

#[path = "cloud_saves_epic_folders.rs"]
mod folders;
#[path = "cloud_saves_epic_restore.rs"]
mod restore;
#[path = "cloud_saves_epic_transport.rs"]
mod transport;

use folders::Filters;
use transport::{Error, Listing, Transport};

pub(super) fn check_save_target(path: &Path) -> io::Result<()> {
    folders::safe_target(path)
}

enum Failure {
    Service(Error),
    Local,
    InvalidSave,
    Changed,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self { Self::Service(error) }
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self { Self::Local }
}

struct Cloud {
    http: Transport,
    access: String,
    account: String,
    app: String,
}

impl Cloud {
    async fn list(&self) -> Result<Listing, Error> {
        self.http.list(&self.access, &self.account, &self.app).await
    }

    async fn reserve(&self, keys: &[String]) -> Result<std::collections::BTreeMap<String, transport::SignedUrl>, Error> {
        self.http.reserve_upload(&self.access, &self.account, &self.app, keys).await
    }
}

pub(super) async fn sync(app: &AppHandle, game: &Game, phase: Phase, resolution: Option<&Resolution>) -> (SyncOutcome, Option<Found>) {
    let result = if phase != Phase::BeforeLaunch {
        tokio::time::timeout(std::time::Duration::from_secs(300), sync_game(app, game, phase, resolution))
            .await.unwrap_or(Err(Failure::Service(Error::Unavailable)))
    } else {
        sync_game(app, game, phase, resolution).await
    };
    result.unwrap_or_else(|error| {
        log_failure(&error);
        (SyncOutcome::Unavailable, None)
    })
}

pub(super) async fn observe(app: &AppHandle, game: &Game, read_bundle: bool) -> Result<Option<EpicCloudObservation>, String> {
    observe_game(app, game, read_bundle).await.map_err(|error| {
        log_failure(&error);
        error.message().to_owned()
    })
}

pub(super) async fn available(app: &AppHandle, game: &Game) -> bool {
    match prepare(app, game).await {
        Ok(context) => context.is_some(),
        Err(error) => {
            if matches!(error, Failure::Service(Error::PermissionDenied)) { log_failure(&error); }
            false
        }
    }
}

fn log_failure(error: &Failure) {
    if !matches!(error, Failure::Service(Error::Disabled)) { crate::log::warn(error.message()); }
}

impl Failure {
    fn message(&self) -> &'static str {
        match self {
            Self::Service(Error::PermissionDenied | Error::Disabled) => "Epic refused access; cloud saves disabled for this account until Aster restarts",
            Self::Service(Error::Unavailable) => "Epic cloud saves are temporarily unavailable",
            Self::Service(_) | Self::InvalidSave => "Epic cloud save data could not be verified",
            Self::Local => "Epic cloud saves stopped on a local file error",
            Self::Changed => "Epic cloud saves stopped because the saves changed during sync",
        }
    }
}

struct SaveContext {
    cloud: Cloud,
    attributes: transport::CloudAttributes,
    root: PathBuf,
    filters: Filters,
}

async fn prepare(app: &AppHandle, game: &Game) -> Result<Option<SaveContext>, Failure> {
    let state = app.state::<AppState>();
    let Some(install) = game.install_dir.as_deref().map(Path::new) else { return Ok(None); };
    let Some((namespace, item)) = crate::store_game_operations::epic_cloud_catalog(&state, game, install) else {
        return Ok(None);
    };
    if !crate::external_stores::epic_signed_in(&state) { return Ok(None); }
    let (access, account, _) = crate::external_stores::epic_account(&state).await
        .map_err(|_| Failure::Service(Error::Unavailable))?;
    let cloud = Cloud { http: Transport::new()?, access, account, app: game.source_id.clone() };
    let Some(attributes) = cloud.http.catalogue(&cloud.access, &cloud.account, &namespace, &item).await? else { return Ok(None); };
    let Some(root) = folders::resolve(&attributes.folder, install, &cloud.account) else { return Err(Failure::InvalidSave); };
    if root == install && attributes.include.is_empty() { return Err(Failure::InvalidSave); }
    let filters = Filters::new(&attributes.include.join(","), &attributes.exclude.join(","));
    Ok(Some(SaveContext { cloud, attributes, root, filters }))
}

async fn observe_game(app: &AppHandle, game: &Game, read_bundle: bool) -> Result<Option<EpicCloudObservation>, Failure> {
    let Some(SaveContext { cloud, root, filters, .. }) = prepare(app, game).await? else { return Ok(None); };
    let listing = cloud.list().await?;
    let inventory = inventory(&root, &filters)?;
    let latest = listing.latest()?;
    let mut verified = false;
    if let Some((_, object)) = latest.filter(|_| read_bundle) {
        let state = app.state::<AppState>();
        let work = Staging::new(state.dir())?;
        let manifest = restore::read_manifest(&cloud.http, object).await.map_err(restore_failure)?;
        let _verified_bundle = restore::stage(&cloud.http, &listing, &manifest, &filters, &work.0.join("download"))
            .await.map_err(restore_failure)?;
        verified = true;
    }
    Ok(Some(EpicCloudObservation {
        local_files: inventory.files.len(), cloud_has_manifest: latest.is_some(), cloud_bundle_verified: verified,
    }))
}

async fn sync_game(app: &AppHandle, game: &Game, phase: Phase, resolution: Option<&Resolution>) -> Result<(SyncOutcome, Option<Found>), Failure> {
    let Some(SaveContext { cloud, attributes, root, filters }) = prepare(app, game).await? else {
        return Ok((SyncOutcome::Unavailable, None));
    };
    let state = app.state::<AppState>();
    let listing = cloud.list().await?;
    let latest = listing.latest()?;
    let inventory = inventory(&root, &filters)?;
    let key = state_key(game, &cloud.account, &root, &attributes);
    let state_path = state.dir().join(STATE);
    let mut history = local::State::try_read(&state_path)?;
    let remote = read_current_manifest(&cloud.http, latest).await?;
    let cloud_marker = remote.as_ref().map(|(marker, _)| marker.clone()).unwrap_or_default();
    let pending_key = format!("{key}|pending");
    // Recover the exact upload before deciding what to do with any newer local changes.
    // The local marker to recover is the one saved before the upload.
    if let (Some((name, object)), Some((_, manifest))) = (latest, remote.as_ref()) {
        if let Some(local_marker) = confirmed_upload(history.0.get(&pending_key), name, manifest) {
            history.0.insert(key.clone(), Synced { local: local_marker, cloud: cloud_marker.clone(), at: now() });
            history.0.remove(&pending_key);
            history.save(&state_path)?;
        } else if let Some(previous) = history.0.get_mut(&key) {
            if matches_legacy_manifest(&previous.cloud, name, object, &cloud_marker)? {
                previous.cloud.clone_from(&cloud_marker);
                history.save(&state_path)?;
            }
        }
    }
    let mut direction = local::direction(history.0.get(&key), &inventory.marker, inventory.files.is_empty(),
        &cloud_marker, latest.is_none());
    // The cloud was emptied after an earlier sync (the player cleared it): with nothing there to
    // overwrite, this PC's saves go up instead of a conflict at every session from then on.
    if latest.is_none() && matches!(direction, Direction::Conflict) && !inventory.files.is_empty() {
        direction = Direction::Upload;
    }
    let seen = format!("{key}|{}|{cloud_marker}", inventory.marker);
    if let Some(resolution) = resolution {
        if seen != resolution.seen {
            failure::log("INFO", Code::SaveConflictChanged, &format!("saves {}: the saves changed after the choice was shown, nothing written", game.id));
            return Ok((SyncOutcome::Unavailable, None));
        }
        if direction == Direction::Conflict { direction = resolution.keep; }
    }
    if phase != Phase::Resolve && direction == Direction::Conflict {
        // The player chooses first (save_conflict.rs); nothing is written before.
        let (files, bytes) = match remote.as_ref() {
            Some((_, manifest)) => restore::contents(manifest, &filters).map_err(restore_failure)?,
            None => (0, 0),
        };
        let modified = latest.and_then(|(_, object)| object.modified());
        let copy = SaveCopy { modified, bytes: Some(bytes), files: Some(files) };
        return Ok((SyncOutcome::Conflict, Some(Found { local: SaveCopy::of(&inventory.files), cloud: copy, seen })));
    }
    let (updated, outcome) = match (direction, phase) {
        (Direction::Download, Phase::BeforeLaunch | Phase::Manual | Phase::Resolve) if latest.is_some() => {
            let work = Staging::new(state.dir())?;
            let (_, manifest) = remote.ok_or(Failure::InvalidSave)?;
            let staged = restore::stage(&cloud.http, &listing, &manifest, &filters, &work.0.join("download"))
                .await.map_err(restore_failure)?;
            // Verify that the observed versions are still current immediately before committing.
            if read_current_manifest(&cloud.http, cloud.list().await?.latest()?).await?
                .is_none_or(|(marker, _)| marker != cloud_marker)
                || inventory.marker != fingerprint(&root, &filters)?
            {
                return Err(Failure::Changed);
            }
            folders::safe_target(&root)?;
            let backups = state.dir().join(BACKUPS);
            folders::safe_target(&backups)?;
            // A copy the player chose to replace is kept for good; a plain sync keeps the newest five.
            if phase == Phase::Resolve {
                if local::keep_aside(&root, &backups, &game.id, "local", now(), &inventory.files)?.is_some() {
                    failure::log("INFO", Code::SaveBackupKept, &format!("saves {}: this PC's copy kept in Save backups before the cloud's", game.id));
                }
            } else {
                local::back_up_files(&root, &backups, &key, now(), &inventory.files)?;
            }
            if inventory.marker != fingerprint(&root, &filters)? { return Err(Failure::Changed); }
            restore::commit(&staged, &root).map_err(restore_failure)?;
            (Synced { local: fingerprint(&root, &filters)?, cloud: cloud_marker, at: now() }, "downloaded")
        }
        (Direction::Upload, Phase::AfterSession | Phase::Manual | Phase::Resolve) if !inventory.files.is_empty() => {
            if let (Phase::Resolve, Some((_, manifest))) = (phase, remote.as_ref()) {
                // The cloud's copy, verified and kept before this PC's goes up over it.
                let work = Staging::new(state.dir())?;
                let staged = restore::stage(&cloud.http, &listing, manifest, &filters, &work.0.join("download"))
                    .await.map_err(restore_failure)?;
                let copy = staged.files_root();
                let backups = state.dir().join(BACKUPS);
                folders::safe_target(&backups)?;
                if local::keep_aside(&copy, &backups, &game.id, "cloud", now(), &local::list(&copy)?)?.is_some() {
                    failure::log("INFO", Code::SaveBackupKept, &format!("saves {}: the cloud's copy kept in Save backups before this PC's", game.id));
                }
            }
            let cloud_marker = upload(&cloud, state.dir(), &root, &filters, &attributes, &inventory, (&listing, &cloud_marker), |manifest, length, digest| {
                history.0.insert(pending_key.clone(), Synced { local: inventory.marker.clone(), cloud: format!("{manifest}|{length}|{digest}"), at: now() });
                history.save(&state_path).map_err(Failure::from)
            }).await?;
            (Synced { local: inventory.marker, cloud: cloud_marker, at: now() }, "uploaded")
        }
        // A conflict is asked above, and the choice replaces it before it gets here.
        (Direction::Conflict, _) => return Ok((SyncOutcome::Conflict, None)),
        _ => return Ok((SyncOutcome::Unchanged, None)),
    };
    history.0.insert(key, updated);
    history.0.remove(&pending_key);
    history.save(&state_path)?;
    tell(app, game, outcome);
    Ok((SyncOutcome::Synced, None))
}

fn state_key(game: &Game, account: &str, root: &Path, attributes: &transport::CloudAttributes) -> String {
    let mut hash = Sha256::new();
    for field in [account, &root.to_string_lossy(), &attributes.include.join(","), &attributes.exclude.join(",")] {
        hash.update(field.as_bytes());
        hash.update([0]);
    }
    format!("{}|epic-{:x}", game.id, hash.finalize())
}

fn restore_failure(error: restore::RestoreError) -> Failure {
    match error {
        restore::RestoreError::Transport(error) => Failure::Service(error),
        restore::RestoreError::Invalid(reason) => {
            crate::log::info(reason);
            Failure::InvalidSave
        }
        restore::RestoreError::Io(error) => error.into(),
        restore::RestoreError::RecoveryRequired(error) => {
            crate::log::warn("Epic cloud save recovery needs the local backup");
            error.into()
        }
    }
}

fn manifest_marker(manifest: &[u8]) -> String {
    format!("manifest-sha256:{:x}", Sha256::digest(manifest))
}

async fn read_current_manifest(
    http: &Transport, entry: Option<(&str, &transport::Object)>,
) -> Result<Option<(String, Vec<u8>)>, Failure> {
    let Some((_, object)) = entry else { return Ok(None); };
    let manifest = restore::read_manifest(http, object).await.map_err(restore_failure)?;
    Ok(Some((manifest_marker(&manifest), manifest)))
}

fn matches_legacy_manifest(
    previous: &str, key: &str, file: &transport::Object, current: &str,
) -> Result<bool, Failure> {
    // A name, timestamp or size cannot prove that the bytes still match the old revision.
    let Some(digest) = current.strip_prefix("manifest-sha256:") else { return Ok(false); };
    if previous.starts_with("manifest-sha256:") || previous.is_empty()
        || !file.hash.as_deref().is_some_and(|hash| hash.eq_ignore_ascii_case(digest))
    {
        return Ok(false);
    }
    let identity = serde_json::to_vec(&(key, &file.hash, &file.last_modified, file.size))
        .map_err(|_| Failure::InvalidSave)?;
    Ok(previous == format!("{:x}", Sha256::digest(identity)))
}

struct Inventory {
    files: Vec<local::SaveFile>,
    marker: String,
}

fn inventory(root: &Path, filters: &Filters) -> Result<Inventory, Failure> {
    folders::safe_target(root)?;
    let files: Vec<_> = local::list(root)?.into_iter().filter(|file| filters.allows(&file.path)).collect();
    let mut hash = Sha256::new();
    hash.update(local::fingerprint(&files));
    let mut total = 0u64;
    for file in &files {
        total = total.checked_add(file.bytes).ok_or(Failure::InvalidSave)?;
        if total > super::MAX_TOTAL || file.bytes > super::MAX_FILE as u64 { return Err(Failure::InvalidSave); }
        let path = root.join(folders::relative(&file.path).ok_or(Failure::InvalidSave)?);
        folders::safe_target(&path)?;
        let mut input = fs::File::open(path)?;
        let mut bounded = io::Read::take(&mut input, file.bytes);
        if io::copy(&mut bounded, &mut hash)? != file.bytes || io::Read::read(&mut input, &mut [0])? != 0 {
            return Err(Failure::Changed);
        }
    }
    Ok(Inventory { files, marker: format!("{:x}", hash.finalize()) })
}

fn fingerprint(root: &Path, filters: &Filters) -> Result<String, Failure> {
    Ok(inventory(root, filters)?.marker)
}

async fn upload(
    cloud: &Cloud, state_dir: &Path, root: &Path, filters: &Filters,
    attributes: &transport::CloudAttributes, local: &Inventory, initial: (&Listing, &str),
    record: impl FnOnce(&str, usize, &str) -> Result<(), Failure>,
) -> Result<String, Failure> {
    let work = Staging::new(state_dir)?;
    let stamp = utc_filename(now()).ok_or(Failure::InvalidSave)?;
    let bundle = writer::package(
        writer::SaveMetadata { app: &cloud.app, account: &cloud.account, build_version: &stamp,
            cloud_folder: &attributes.folder, cloud_folder_mac: None },
        local.files.iter().map(|file| (file.path.clone(), file.bytes)),
        |name| {
            let relative = folders::relative(name).ok_or_else(|| io::Error::other("invalid save path"))?;
            let path = root.join(relative);
            folders::safe_target(&path)?;
            fs::File::open(path)
        },
        |key, bytes| {
            let path = work.0.join(key);
            if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
            fs::write(path, bytes)
        },
    )?.ok_or(Failure::InvalidSave)?;

    let (initial, initial_marker) = initial;
    let first = initial.manifest_snapshot();
    if first.iter().any(|entry| entry.0 >= bundle.manifest_path) || cloud.list().await?.manifest_snapshot() != first
        || fingerprint(root, filters)? != local.marker
    {
        return Err(Failure::Changed);
    }
    // Remembered before anything is sent: if the confirmation is lost, the next sync can tell this
    // exact manifest (name, size and SHA-256) from one another device uploaded.
    record(&bundle.manifest_path, bundle.manifest.len(), &format!("{:x}", Sha256::digest(&bundle.manifest)))?;
    // Reserve chunks first. A failed transfer cannot leave a newer manifest pointing at missing data.
    if !bundle.chunk_paths.is_empty() {
        let links = cloud.reserve(&bundle.chunk_paths).await?;
        for key in &bundle.chunk_paths {
            cloud.http.write(links.get(key).ok_or(Failure::InvalidSave)?, fs::read(work.0.join(key))?).await?;
        }
    }
    if cloud.list().await?.manifest_snapshot() != first || fingerprint(root, filters)? != local.marker {
        return Err(Failure::Changed);
    }
    let key = bundle.manifest_path;
    let links = cloud.reserve(std::slice::from_ref(&key)).await?;
    let pending = cloud.list().await?;
    if !pending.unchanged_for_publish(&first, &key) {
        return Err(Failure::Changed);
    }
    if let Some((previous, _)) = initial.latest()? {
        let object = pending.object(previous).ok_or(Failure::Changed)?;
        if read_current_manifest(&cloud.http, Some((previous, object))).await?
            .is_none_or(|(marker, _)| marker != initial_marker)
        {
            return Err(Failure::Changed);
        }
    }
    if fingerprint(root, filters)? != local.marker {
        return Err(Failure::Changed);
    }
    // A lost response could mean the object was committed. Re-read it rather than sending it twice.
    let length = bundle.manifest.len();
    let digest = Sha256::digest(&bundle.manifest);
    let upload = cloud.http.write(links.get(&key).ok_or(Failure::InvalidSave)?, bundle.manifest).await;
    if matches!(upload, Err(Error::AlreadyExists)) { return Err(Failure::Changed); }
    let saved = cloud.list().await?;
    let latest = saved.latest()?;
    let (_, object) = latest.filter(|(name, _)| *name == key).ok_or(Failure::Changed)?;
    if !saved.unchanged_except(&first, &key) { return Err(Failure::Changed); }
    let reply = cloud.http.read(object.read.as_ref().ok_or(Failure::InvalidSave)?, length).await?;
    if reply.len() != length || Sha256::digest(&reply) != digest { return Err(Failure::Changed); }
    Ok(manifest_marker(&reply))
}

/// Match a published manifest to the exact upload this PC recorded before sending it.
fn confirmed_upload(pending: Option<&Synced>, name: &str, manifest: &[u8]) -> Option<String> {
    let pending = pending?;
    let mut fields = pending.cloud.rsplitn(3, '|');
    let (digest, length, recorded) = (fields.next()?, fields.next()?.parse::<usize>().ok()?, fields.next()?);
    (recorded == name && length == manifest.len() && format!("{:x}", Sha256::digest(manifest)) == digest)
        .then(|| pending.local.clone())
}

fn utc_filename(seconds: i64) -> Option<String> {
    let date = time::OffsetDateTime::from_unix_timestamp(seconds).ok()?;
    Some(format!("{:04}.{:02}.{:02}-{:02}.{:02}.{:02}",
        date.year(), u8::from(date.month()), date.day(), date.hour(), date.minute(), date.second()))
}

struct Staging(PathBuf);

impl Staging {
    fn new(base: &Path) -> io::Result<Self> {
        folders::safe_target(base)?;
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| io::Error::other("could not choose a staging folder"))?;
        let path = base.join(format!(".epic-save-{:032x}", u128::from_le_bytes(nonce)));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_upload_confirmation_recovers_the_baseline_for_new_local_changes() {
        let ours = "manifests/2026.12.09-16.10.04.manifest";
        let digest = format!("{:x}", Sha256::digest(b"manifest"));
        let pending = Synced { local: "saved-files".into(), cloud: format!("{ours}|8|{digest}"), at: 1_796_830_000 };
        let local = confirmed_upload(Some(&pending), ours, b"manifest").unwrap();
        let cloud = manifest_marker(b"manifest");
        let baseline = Synced { local, cloud: cloud.clone(), at: 1_796_830_000 };
        assert!(matches!(local::direction(Some(&baseline), "new-files", false, &cloud, false), Direction::Upload));
        assert_eq!(confirmed_upload(Some(&pending), ours, b"manifesT"), None);
        assert_eq!(confirmed_upload(Some(&pending), ours, b"manifests"), None);
        assert_eq!(confirmed_upload(Some(&pending), "manifests/2026.12.09-16.10.05.manifest", b"manifest"), None);
        assert_eq!(confirmed_upload(None, ours, b"manifest"), None);
        // A record from before the digest was kept proves nothing.
        let old = Synced { local: "files".into(), cloud: format!("{ours}|8"), at: 1_796_830_000 };
        assert_eq!(confirmed_upload(Some(&old), ours, b"manifest"), None);
    }

    #[test]
    fn legacy_manifest_migration_requires_the_same_verified_digest() {
        let name = "manifests/2026.12.09-16.10.04.manifest";
        let marker = manifest_marker(b"manifest");
        let mut object = transport::Object { hash: None, last_modified: None, size: Some(8), locked: false, read: None };
        let old_marker = |object: &transport::Object| {
            let identity = serde_json::to_vec(&(name, &object.hash, &object.last_modified, object.size)).unwrap();
            format!("{:x}", Sha256::digest(identity))
        };
        assert!(matches!(matches_legacy_manifest(&old_marker(&object), name, &object, &marker), Ok(false)));
        object.hash = Some(format!("{:x}", Sha256::digest(b"manifest")));
        assert!(matches!(matches_legacy_manifest(&old_marker(&object), name, &object, &marker), Ok(true)));
        assert!(matches!(matches_legacy_manifest(&old_marker(&object), name, &object, &manifest_marker(b"manifesT")), Ok(false)));
    }

    #[test]
    fn upload_names_use_utc_with_a_lexical_sort_order() {
        assert_eq!(utc_filename(0).as_deref(), Some("1970.01.01-00.00.00"));
        assert!(utc_filename(1_700_000_000) < utc_filename(1_700_000_001));
    }
}
