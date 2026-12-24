//! Only the observer that submitted a new install may cancel it. A restart,
//! a passive observer and an ambiguous Steam response confer no such right.
use super::*;
use crate::steam_update_client::{self as client, removal, LiveTransfer};
use crate::vdf::Vdf;
use std::{
    fs, io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use tokio::sync::oneshot;
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, FileIdInfo, GetFileInformationByHandleEx, SetFileInformationByHandle, FILE_ID_INFO,
    DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const UNCERTAIN: &str = "Steam hasn't confirmed the cancellation. Check the download status.";
pub(super) const RESIDUE: &str = "Steam canceled the installation, but some files may still be in the library.";
const RETRY: &str = "Steam is busy with this game. Try again when it has finished";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rearm { Rearmed, Superseded, Retired }

fn unsent_reply(reason: String, status: Rearm) -> String {
    if status == Rearm::Rearmed && reason == UNCERTAIN { RETRY.into() } else { reason }
}

type Reply = oneshot::Sender<Result<(), String>>;
static ATTEMPTS: Mutex<BTreeMap<u32, Attempt>> = Mutex::new(BTreeMap::new());
static CONTROLS: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

pub(super) struct Control(u32);

pub(super) fn control(appid: u32) -> Result<Control, String> {
    CONTROLS.lock().unwrap().insert(appid).then_some(()).ok_or("Steam is busy")?;
    Ok(Control(appid))
}

impl Drop for Control {
    fn drop(&mut self) {
        CONTROLS.lock().unwrap().remove(&self.0);
    }
}

pub(super) struct Attempt {
    appid: u32,
    client: sysinfo::Pid,
    user: u32,
    apps: PathBuf,
    existing: BTreeSet<String>,
    folder: Option<String>,
    ready: bool,
    request: Option<(Control, Reply)>,
}

pub(super) fn forget(appid: u32) {
    ATTEMPTS.lock().unwrap().remove(&appid);
}

// This only decides whether a new progress report is needed. It never
// authorizes cancellation or substitutes for the current client check.
pub(super) fn candidate(appid: u32) -> bool {
    ATTEMPTS.lock().unwrap().get(&appid).is_some_and(|a| a.ready && a.request.is_none())
}

pub(super) fn cancelable(appid: u32) -> bool {
    if !candidate(appid) { return false; }
    let Some(client) = removal::client_pid() else { return false; };
    let active = ATTEMPTS.lock().unwrap();
    active.get(&appid).is_some_and(|a| a.client == client && a.ready && a.request.is_none()
        && crate::steam_local_stats::active_user() == Some(a.user))
}

pub(super) async fn request(appid: u32) -> Result<(), String> {
    let permit = control(appid)?;
    let (send, receive) = oneshot::channel();
    {
        let mut active = ATTEMPTS.lock().unwrap();
        let attempt = active.get_mut(&appid).filter(|a| a.ready && a.request.is_none()).ok_or(UNCERTAIN)?;
        attempt.request = Some((permit, send));
    }
    receive.await.map_err(|_| UNCERTAIN)?
}

fn incomplete(m: &Manifest) -> bool {
    // UpdateRequired without FullyInstalled. Reject validation, patching,
    // committing, stopping, removal and any future or unknown state.
    const ALLOWED: u32 = 2 | 256 | 512 | 1024 | 524_288 | 1_048_576;
    m.downloading() && m.flags & !ALLOWED == 0 && m.build_id == Some(0)
        && m.downloaded.is_some_and(|done| done < m.to_download)
        && (m.to_stage == 0 || m.staged < m.to_stage)
}

fn eligible(m: &Manifest, live: &LiveTransfer) -> bool {
    incomplete(m) && live.controllable && live.partial_progress && live.percent < 100.0
        && (live.phase == "paused" || live.phase == "downloading" && live.downloaded < live.total)
}

fn paused(m: &Manifest) -> bool {
    // The local Downloads page must separately confirm a pause. A cached
    // "paused" can also mean Steam exited or is still stopping the update.
    incomplete(m) && m.flags & !(2 | 512 | 1024) == 0
}

fn manifest_state(text: &str) -> Option<Vdf> {
    let Vdf::Obj(mut roots) = crate::vdf::parse_strict(text.trim_start_matches('\u{feff}'))? else { return None };
    let (key, state) = roots.pop()?;
    if !roots.is_empty() || !key.eq_ignore_ascii_case("AppState") { return None; }
    let mut keys = BTreeSet::new();
    if state.entries().iter().any(|(key, _)| !keys.insert(key.to_ascii_lowercase())) { return None; }
    Some(state)
}

// Steam records references to its own redistributables before the game is
// installed. These point to a separate app, never to a folder we may remove.
fn only_common_redistributables(shared: &Vdf) -> bool {
    let Vdf::Obj(entries) = shared else { return false };
    let mut seen = BTreeSet::new();
    entries.iter().all(|(depot, owner)| {
        owner.as_str() == Some("228980") && !depot.starts_with('0')
            && depot.bytes().all(|b| b.is_ascii_digit())
            && depot.parse::<u32>().is_ok_and(|id| seen.insert(id))
    })
}

fn folder_name(text: &str, appid: u32) -> Option<String> {
    let state = manifest_state(text)?;
    let name = state.str("installdir")?;
    if matches!(appid, 0 | 228980) || state.str("appid")? != appid.to_string()
        || name.trim().is_empty() || name.contains(['/', '\\', ':']) || name.ends_with(['.', ' '])
        || ["Steamworks Shared", "_CommonRedist"].iter().any(|dir| name.trim().eq_ignore_ascii_case(dir))
        || state.get("InstalledDepots").is_some_and(|v| !matches!(v, Vdf::Obj(items) if items.is_empty()))
        || state.get("SharedDepots").is_some_and(|v| !only_common_redistributables(v)) {
        return None;
    }
    Some(name.to_owned())
}

fn missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

fn plain(path: &Path) -> bool {
    if !path.is_absolute() { return false; }
    // Check parents before the leaf. symlink_metadata follows intermediate junctions.
    let parents: Vec<_> = path.ancestors().collect();
    parents.into_iter().rev().all(|p| match fs::symlink_metadata(p) {
        Ok(m) => m.is_dir() && !crate::replaced_media::reparse_point(&m),
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    })
}

fn existing_folders(common: &Path) -> Option<BTreeSet<String>> {
    if !plain(common) { return None; }
    if missing(common) { return Some(BTreeSet::new()); }
    fs::read_dir(common).ok()?.map(|entry| {
        Some(entry.ok()?.file_name().to_str()?.to_lowercase())
    }).collect()
}

fn unused_folder(apps: &Path, name: &str, own_manifest: Option<&Path>) -> bool {
    let Ok(entries) = fs::read_dir(apps) else { return false };
    let name = name.to_lowercase();
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let file = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !file.starts_with("appmanifest_") || !file.ends_with(".acf") { continue; }
        let path = entry.path();
        if own_manifest == Some(path.as_path()) { continue; }
        let Ok(info) = fs::symlink_metadata(&path) else { return false };
        if !info.is_file() || info.len() > 1_048_576 || crate::replaced_media::reparse_point(&info) { return false; }
        let Ok(text) = fs::read_to_string(path) else { return false };
        let Some(state) = manifest_state(&text) else { return false };
        let Some(other) = state.str("installdir") else { return false };
        if other.trim().is_empty() || other.contains(['/', '\\', ':'])
            || other.trim_end_matches(['.', ' ']).to_lowercase() == name {
            return false;
        }
    }
    true
}

// Steam may retain empty directories. Capture the volume and file index before
// asking it to uninstall, then use the verified handle itself for disposition.
// ReFS needs the full 128-bit identifier, even for empty directories.
type DirectoryId = (u64, u128);
fn directory(path: &Path, delete: bool) -> Option<(fs::File, DirectoryId)> {
    if !plain(path) { return None; }
    let mut options = fs::OpenOptions::new();
    options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .access_mode(FILE_READ_ATTRIBUTES | if delete { DELETE } else { 0 });
    if delete { options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE); }
    let handle = options.open(path).ok()?;
    let meta = handle.metadata().ok()?;
    if !meta.is_dir() || crate::replaced_media::reparse_point(&meta) { return None; }
    let mut info = FILE_ID_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(), FileIdInfo, std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    let id = u128::from_le_bytes(info.FileId.Identifier);
    if ok == 0 || id == 0 { return None; }
    Some((handle, (info.VolumeSerialNumber, id)))
}

// An inaccessible or redirected directory is not evidence that the path is absent.
// Only a confirmed absence can match a second absence after connecting to Steam.
fn directory_snapshot(path: &Path) -> Result<Option<DirectoryId>, &'static str> {
    if !plain(path) { return Err(UNCERTAIN); }
    if missing(path) { return Ok(None); }
    directory(path, false).map(|(_, key)| Some(key)).ok_or(UNCERTAIN)
}

fn clear_empty(path: &Path, expected: Option<DirectoryId>) -> bool {
    if !plain(path) { return false; }
    if missing(path) { return true; }
    let Some((handle, identity)) = directory(path, true) else { return false };
    if Some(identity) != expected || !fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none()) {
        return false;
    }
    // The kernel also refuses disposition if a file arrives after read_dir.
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    let marked = unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(), FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(), std::mem::size_of_val(&disposition) as u32,
        )
    };
    drop(handle);
    marked != 0 && missing(path)
}

fn no_patches(apps: &Path, appid: u32) -> bool {
    let prefix = format!("state_{appid}_");
    ["temp", "downloading"].iter().all(|base| {
        let path = apps.join(base);
        if !plain(&path) { return false; }
        if missing(&path) { return true; }
        fs::read_dir(path).is_ok_and(|mut items| items.all(|e| e.is_ok_and(|item|
            !item.file_name().to_string_lossy().to_ascii_lowercase().starts_with(&prefix))))
    })
}

fn workshop_clear(apps: &Path, appid: u32) -> bool {
    let workshop = apps.join("workshop");
    if !plain(&workshop) || !apps.is_dir() { return false; }
    if missing(&workshop) { return true; }
    missing(&workshop.join(format!("appworkshop_{appid}.acf"))) &&
        ["content", "downloads", "temp"].iter().all(|base| {
            let path = workshop.join(base).join(appid.to_string());
            plain(&path) && missing(&path)
        })
}

// Steam addresses the uninstall by AppID, not by drive. A game can have
// Workshop data on a previous volume even without an app manifest there.
fn workshop_clear_in_libraries(apps: &Path, appid: u32) -> bool {
    let Some(root) = steam::steam_root() else { return false; };
    let Some(libraries) = steam::cancellation_libraries(&root) else { return false; };
    workshop_clear(apps, appid) && libraries.iter().all(|library| {
        let other = library.join("steamapps");
        other == apps || workshop_clear(&other, appid)
    })
}

const CONFIRM: Duration = Duration::from_secs(25);
const REMOVING: Duration = Duration::from_secs(600);

fn keep_confirming(elapsed: Duration, last_removing: Duration) -> bool {
    elapsed < REMOVING && elapsed.saturating_sub(last_removing) < CONFIRM
}

impl Attempt {
    pub(super) fn before(appid: u32, root: &str) -> Option<Self> {
        let apps = Path::new(root).join("steamapps");
        let attempt = Self {
            appid, apps, client: removal::client_pid()?,
            user: crate::steam_local_stats::active_user().filter(|id| *id != 0)?,
            existing: BTreeSet::new(), folder: None, ready: false, request: None,
        };
        if !attempt.absent() || !attempt.staging_absent()
            || !workshop_clear_in_libraries(&attempt.apps, appid) { return None; }
        let existing = existing_folders(&attempt.apps.join("common"))?;
        Some(Self { existing, ..attempt })
    }

    pub(super) fn register(self) {
        ATTEMPTS.lock().unwrap().insert(self.appid, self);
    }

    fn manifest(&self) -> PathBuf {
        self.apps.join(format!("appmanifest_{}.acf", self.appid))
    }

    fn absent(&self) -> bool {
        plain(&self.apps) && self.apps.is_dir() && missing(&self.manifest())
            && steam::manifest_path(self.appid).is_none()
    }

    fn staging_absent(&self) -> bool {
        ["downloading", "temp"].iter().all(|base| {
            let path = self.apps.join(base).join(self.appid.to_string());
            plain(&path) && missing(&path)
        }) && no_patches(&self.apps, self.appid)
    }

    fn identify(&self, require_pause: bool) -> Option<String> {
        let path = self.manifest();
        let (record, text) = steam::unique_transfer(self.appid, &path)?;
        if !incomplete(&record) || require_pause && !paused(&record) { return None; }
        let folder = folder_name(&text, self.appid)?;
        if self.existing.contains(&folder.to_lowercase()) || !plain(&self.apps.join("common").join(&folder)) {
            return None;
        }
        Some(folder)
    }

    fn same_session(&self) -> bool {
        crate::steam_local_stats::active_user() == Some(self.user) && removal::client_pid() == Some(self.client)
    }

    fn check(&self, app: &AppHandle, id: &str, require_pause: bool) -> bool {
        let state = app.state::<AppState>();
        self.same_session() && crate::steam_access::verify(&state).is_ok()
            && crate::find_game(&state, id).is_some_and(|game| !game.installed && game.source == "steam")
            && !state.running.lock().unwrap().iter().any(|game| game.id == id)
            && self.folder.is_some() && self.identify(require_pause) == self.folder
    }

    fn rearm(mut self, active: &mut BTreeMap<u32, Self>) -> Rearm {
        let std::collections::btree_map::Entry::Vacant(slot) = active.entry(self.appid)
            else { return Rearm::Superseded; };
        self.ready = false;
        slot.insert(self);
        Rearm::Rearmed
    }

    // Never replay the operation. Let a fresh observation offer the user
    // another choice only when the previous operation was not dispatched.
    async fn unsent(self, app: &AppHandle, id: &str, reason: String) -> Result<(), String> {
        client::invalidate_transfers().await;
        let appid = self.appid;
        let status = if self.check(app, id, false) && workshop_clear_in_libraries(&self.apps, appid) {
            self.rearm(&mut ATTEMPTS.lock().unwrap())
        } else { Rearm::Retired };
        crate::log::info(&format!("Steam cancel unsent steam:{appid}: {status:?}"));
        Err(unsent_reply(reason, status))
    }

    pub(super) async fn cancel(self, app: &AppHandle, id: &str) -> Result<(), String> {
        if !self.check(app, id, false) || !workshop_clear_in_libraries(&self.apps, self.appid) {
            return Err(UNCERTAIN.into());
        }
        let pause = async {
            // The observer's last sample may predate the player's confirmation.
            let (_, transfers) = client::read_transfers(Some(Instant::now())).await.map_err(|_| UNCERTAIN)?;
            let (record, _) = steam::unique_transfer(self.appid, &self.manifest()).ok_or(UNCERTAIN)?;
            if !transfers.get(&self.appid).is_some_and(|now| eligible(&record, now))
                || !self.check(app, id, false) { return Err(UNCERTAIN.to_owned()); }
            let guard = client::menu_guard(self.appid)?;
            client::pause_transfer(self.appid).await?;
            // PauseAppUpdate can also report success for a completed download.
            let start = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_millis(300)).await;
                if client::live_transfer(self.appid).await.is_some_and(|t| t.phase == "paused" && t.partial_progress && t.percent < 100.0)
                    && self.check(app, id, true) { return Ok(guard); }
                if start.elapsed() >= Duration::from_secs(8) { return Err(UNCERTAIN.to_owned()); }
            }
        }.await;
        let guard = match pause {
            Ok(guard) => guard,
            Err(reason) => return self.unsent(app, id, reason).await,
        };
        let folder = self.folder.clone().ok_or(UNCERTAIN)?;
        let folder = folder.as_str();
        if !unused_folder(&self.apps, folder, Some(&self.manifest())) {
            drop(guard);
            return self.unsent(app, id, UNCERTAIN.into()).await;
        }
        let common = self.apps.join("common").join(folder);
        let appid = self.appid.to_string();
        let mut directories = Vec::with_capacity(3);
        for (kind, name) in [("common", folder), ("downloading", appid.as_str()), ("temp", appid.as_str())] {
            let path = self.apps.join(kind).join(name);
            let Ok(identity) = directory_snapshot(&path) else {
                drop(guard);
                return self.unsent(app, id, UNCERTAIN.into()).await;
            };
            directories.push((kind, path, identity));
        }
        let response = removal::cancel_paused(self.appid, self.client, || {
            self.check(app, id, true)
                && workshop_clear_in_libraries(&self.apps, self.appid)
                && unused_folder(&self.apps, folder, Some(&self.manifest()))
                && directories.iter().all(|(_, path, identity)| directory_snapshot(path) == Ok(*identity))
        }).await;
        drop(guard);
        crate::log::info(&format!("Steam cancel fresh {id}: {response:?}"));
        if response == removal::UninstallRequest::Unsupported
            && directories.iter().all(|(_, path, identity)| directory_snapshot(path) == Ok(*identity)) {
            return self.unsent(app, id, UNCERTAIN.into()).await;
        }
        if !matches!(response, removal::UninstallRequest::Accepted | removal::UninstallRequest::Lost) {
            return Err(UNCERTAIN.into());
        }
        self.confirm_removal().await?;
        let state = app.state::<AppState>();
        let safe = || self.same_session() && self.absent() && crate::steam_access::verify(&state).is_ok()
            && !state.running.lock().unwrap().iter().any(|game| game.id == id)
            && !ATTEMPTS.lock().unwrap().contains_key(&self.appid);
        if !safe() { return Err(UNCERTAIN.into()); }

        let mut clean = true;
        for (kind, path, identity) in directories {
            let shared = path == common && !missing(&path) && !unused_folder(&self.apps, folder, None);
            if !safe() { return Err(UNCERTAIN.into()); }
            if shared || !clear_empty(&path, identity) {
                crate::log::warn(&format!("Steam cancel fresh {id}: retained {kind}"));
                clean = false;
            }
        }
        if !safe() { return Err(UNCERTAIN.into()); }
        if clean && self.staging_absent() && missing(&common)
            && workshop_clear_in_libraries(&self.apps, self.appid) { return Ok(()); }
        crate::log::warn(&format!("Steam cancel fresh {id}: cleanup not confirmed, retained any unverified data"));
        Err(RESIDUE.into())
    }

    // Never repeat a request after a lost reply. Require both the client
    // and the selected mounted library to confirm removal.
    async fn confirm_removal(&self) -> Result<(), String> {
        let start = Instant::now();
        let mut was_absent = false;
        let mut reason = "library-unverified";
        let mut last_removing = Duration::ZERO;
        while keep_confirming(start.elapsed(), last_removing) {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if !self.same_session() { reason = "session-changed"; break; }
            let absent = self.absent();
            if !absent && steam::read_title_manifest(self.appid, &self.manifest())
                .is_some_and(|m| m.flags & 2048 != 0 && m.flags & 4 == 0 && m.build_id == Some(0)) {
                last_removing = start.elapsed();
            }
            reason = if was_absent && absent {
                use removal::AbsenceCheck;
                match removal::check_absence(self.appid, self.client).await {
                    AbsenceCheck::Absent => return Ok(()),
                    AbsenceCheck::Listed => "queue-entry",
                    AbsenceCheck::Completed => "completed-row",
                    AbsenceCheck::NoChannel => "no-channel",
                    AbsenceCheck::Unreadable => "reply-unreadable",
                    AbsenceCheck::Timeout => "read-timeout",
                }
            } else { "library-unverified" };
            was_absent = absent;
        }
        // Record only the final observation; a transient read error that
        // recovers is not a failed cancellation. Never repeat the request.
        crate::log::info(&format!("Steam cancel check steam:{}: {reason}", self.appid));
        Err(UNCERTAIN.into())
    }
}

pub(super) fn observe(appid: u32, record: Option<Manifest>, live: Option<&LiveTransfer>) -> Option<(Attempt, Reply, Control)> {
    let mut active = ATTEMPTS.lock().unwrap();
    let attempt = active.get_mut(&appid)?;
    if crate::steam_local_stats::active_user() != Some(attempt.user)
        || record.is_some_and(|m| m.flags & (4 | 2048) != 0 || m.build_id.unwrap_or(0) > 0)
        || record.is_none() && attempt.folder.is_some() {
        active.remove(&appid);
        return None;
    }
    attempt.ready = record.zip(live).is_some_and(|(m, now)| eligible(&m, now));
    if attempt.ready && attempt.folder.is_none() {
        attempt.folder = attempt.identify(false);
        attempt.ready = attempt.folder.is_some();
    }
    let (permit, send) = attempt.request.take()?;
    if !attempt.ready || send.is_closed() { return None; }
    Some((active.remove(&appid)?, send, permit))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARTIAL: Manifest = Manifest {
        flags: 1026, build_id: Some(0), to_download: 100, downloaded: Some(40), to_stage: 300, staged: 75,
    };

    #[test]
    fn pause_failure_requires_fresh_observation_and_never_replaces_a_new_install() {
        let attempt = |user| Attempt {
            appid: 91, client: sysinfo::Pid::from_u32(7), user,
            apps: PathBuf::new(), existing: BTreeSet::new(), folder: Some("Game".into()),
            ready: true, request: None,
        };
        let mut active = BTreeMap::new();
        assert_eq!(attempt(1).rearm(&mut active), Rearm::Rearmed);
        assert!(!active[&91].ready);
        assert!(active[&91].request.is_none());
        active.insert(91, attempt(2));
        assert_eq!(attempt(1).rearm(&mut active), Rearm::Superseded);
        assert_eq!(active[&91].user, 2);
        assert!(active[&91].ready);
    }

    #[test]
    fn only_a_rearmed_unsent_cancellation_invites_another_attempt() {
        assert_eq!(unsent_reply(UNCERTAIN.into(), Rearm::Rearmed), RETRY);
        for status in [Rearm::Retired, Rearm::Superseded] {
            assert_eq!(unsent_reply(UNCERTAIN.into(), status), UNCERTAIN);
        }
        for reason in ["Steam is busy", "Steam's background update control isn't available", "Return to Aster to continue"] {
            assert_eq!(unsent_reply(reason.into(), Rearm::Rearmed), reason);
        }
    }

    #[test]
    fn existing_or_ambiguous_installs_never_qualify() {
        assert!(incomplete(&PARTIAL));
        for flags in [0, 4, 6, 1024, 1030, 1026 | 2048, 1026 | 131072, 1026 | 2097152, 1026 | 4194304, 1026 | 8388608] {
            assert!(!incomplete(&Manifest { flags, ..PARTIAL }));
        }
        for build_id in [Some(17), None] {
            assert!(!incomplete(&Manifest { build_id, ..PARTIAL }));
        }
        for downloaded in [Some(100), Some(101), None] {
            assert!(!incomplete(&Manifest { downloaded, ..PARTIAL }));
        }
        assert!(!incomplete(&Manifest { staged: 300, ..PARTIAL }));
        assert!(!paused(&Manifest { flags: 1026 | 256, ..PARTIAL }));
        assert!(!paused(&Manifest { flags: 1026 | 1048576, ..PARTIAL }));
        assert!(paused(&Manifest { flags: 1026 | 512, ..PARTIAL }));
    }

    #[test]
    fn a_stale_disk_counter_cannot_override_a_live_completion() {
        let mut live = LiveTransfer { step: "active", counter: "overview", phase: "downloading", stopping: false, controllable: true, partial_progress: true, paused_head: false, position: 0,
            percent: 40.0, downloaded: 40, total: 100 };
        assert!(eligible(&PARTIAL, &live));
        live.phase = "installing";
        assert!(!eligible(&PARTIAL, &live));
        live.phase = "paused";
        assert!(eligible(&PARTIAL, &live));
        live.partial_progress = false;
        assert!(!eligible(&PARTIAL, &live));
        live.partial_progress = true;
        live.percent = 100.0;
        assert!(!eligible(&PARTIAL, &live));
    }

    #[test]
    fn identity_requires_one_local_folder_and_no_installed_depots() {
        let record = |name, depots| format!(r#""AppState" {{ "appid" "91" "installdir" "{name}" {depots} }}"#);
        assert_eq!(folder_name(&record("Game", ""), 91).as_deref(), Some("Game"));
        assert!(folder_name(&record("Game", r#""SharedDepots" { "92" "93" }"#), 91).is_none());
        assert!(folder_name(&record("Game", ""), 92).is_none());
        assert!(folder_name(&record("Game", r#""InstalledDepots" { "92" {} }"#), 91).is_none());
        for name in ["", "..", "sub/path", "X:", "Game.", "SteamWorks Shared", "_commonredist"] {
            assert!(folder_name(&record(name, ""), 91).is_none());
        }
    }

    #[test]
    fn metro_and_blacktail_reference_shared_runtimes_before_installation() {
        let metro = r#""AppState"
        {
            "appid" "286690"
            "LauncherPath" "c:\\program files (x86)\\steam\\steam.exe"
            "StateFlags" "1538"
            "installdir" "Metro 2033 Redux"
            "buildid" "0"
            "BytesToDownload" "14853019168"
            "BytesDownloaded" "1537936096"
            "BytesToStage" "19263768945"
            "BytesStaged" "1480177949"
            "InstalledDepots" {}
            "SharedDepots"
            {
                "228983" "228980"
                "228984" "228980"
                "228990" "228980"
                "229032" "228980"
            }
            "StagedDepots" { "286691" { "manifest" "1680154958357759661" "size" "18857686864" "dlcappid" "0" } }
        }"#;
        assert_eq!(folder_name(metro, 286690).as_deref(), Some("Metro 2033 Redux"));
        assert_eq!(manifest_state(metro).unwrap().str("StateFlags"), Some("1538"));
        assert!(folder_name(&metro.replace(r#""InstalledDepots" {}"#, r#""InstalledDepots" { "286691" {} }"#), 286690).is_none());
        assert!(folder_name(&metro.replace(r#""229032" "228980""#, r#""229032" "1532690""#), 286690).is_none());
        let blacktail = r#""AppState" {
            "appid" "1532690" "installdir" "BLACKTAIL"
            "SharedDepots" { "228989" "228980" "228990" "228980" }
        }"#;
        assert_eq!(folder_name(blacktail, 1532690).as_deref(), Some("BLACKTAIL"));
    }

    #[test]
    fn ambiguous_shared_depots_never_authorize_cancellation() {
        let record = |extra| format!(r#""AppState" {{ "appid" "91" "installdir" "Game" {extra} }}"#);
        for extra in [
            r#""APPID" "91""#, r#""InstallDir" "Other""#, r#""InstalledDepots" """#,
            r#""SharedDepots" "228980""#, r#""SharedDepots" {} "shareddepots" {}"#,
            r#""SharedDepots" { "228983" "228980" "228983" "228980" }"#,
            r#""SharedDepots" { "0" "228980" }"#, r#""SharedDepots" { "02" "228980" }"#,
            r#""SharedDepots" { "+9" "228980" }"#, r#""SharedDepots" { "4294967296" "228980" }"#,
            r#""SharedDepots" { "9" {} }"#, r#""SharedDepots" { "9" }"#,
            r#""SharedDepots" { "9" "228980""#, r#""SharedDepots" { "9" "228980" {} }"#,
        ] {
            assert!(folder_name(&record(extra), 91).is_none(), "{extra}");
        }
        assert!(folder_name(&record("").repeat(2), 91).is_none());
        assert!(folder_name(&record("").replace("91", "228980"), 228980).is_none());
    }

    #[test]
    #[ignore = "Read-only check while Metro 2033 Redux is a partial Steam install"]
    fn read_partial_metro_manifest_without_changing_the_transfer() {
        let path = steam::manifest_path(286690).expect("Metro manifest");
        let (record, text) = steam::unique_transfer(286690, &path).expect("one Metro manifest");
        assert!(incomplete(&record));
        let name = folder_name(&text, 286690).expect("partial Metro install");
        assert_eq!(name, "Metro 2033 Redux");
        assert!(unused_folder(path.parent().unwrap(), &name, Some(&path)));
    }

    #[test]
    fn cancellation_distinguishes_absence_from_an_unverified_or_replaced_directory() {
        let root = std::env::temp_dir().join(format!("aster-fresh-check-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for (kind, name) in [("common", "Game"), ("downloading", "91"), ("temp", "91")] {
            let parent = root.join(kind);
            let path = parent.join(name);
            fs::create_dir(&parent).unwrap();
            let absent = directory_snapshot(&path);
            assert_eq!(absent, Ok(None));
            fs::write(&path, b"keep").unwrap();
            assert_eq!(directory_snapshot(&path), Err(UNCERTAIN));
            assert_eq!(fs::read(&path).unwrap(), b"keep");
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            let original = directory_snapshot(&path).unwrap().unwrap();
            assert_eq!(directory_snapshot(&path), Ok(Some(original)));
            let moved = parent.join("original");
            fs::rename(&path, &moved).unwrap();
            assert_eq!(directory_snapshot(&path), absent);
            fs::create_dir(&path).unwrap();
            assert_ne!(directory_snapshot(&path).unwrap().unwrap(), original);
            fs::remove_dir(&path).unwrap();
            fs::remove_dir(moved).unwrap();
            fs::remove_dir(parent).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn cleanup_requires_the_same_empty_directory_and_never_removes_children() {
        let root = std::env::temp_dir().join(format!("aster-fresh-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("Game");
        fs::create_dir(&dir).unwrap();
        let key = directory(&dir, false).unwrap().1;
        assert!(!clear_empty(&dir, None));
        assert!(!clear_empty(&dir, Some((key.0, key.1 ^ (1u128 << 96)))));
        assert!(!clear_empty(&dir, Some((key.0 ^ (1u64 << 48), key.1))));
        let child = dir.join("custom");
        fs::create_dir(&child).unwrap();
        assert!(!clear_empty(&dir, Some(key)));
        fs::remove_dir(&child).unwrap();
        fs::write(&child, b"keep").unwrap();
        assert!(!clear_empty(&dir, Some(key)));
        assert_eq!(fs::read(&child).unwrap(), b"keep");
        fs::remove_file(child).unwrap();
        assert!(clear_empty(&dir, Some(key)));
        assert!(missing(&dir));
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn cleanup_respects_shared_directories_and_app_specific_patch_files() {
        let root = std::env::temp_dir().join(format!("aster-fresh-share-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let other = root.join("appmanifest_91.acf");
        fs::write(&other, r#""AppState" { "appid" "91" "installdir" "My Game" }"#).unwrap();
        assert!(!unused_folder(&root, "MY GAME", None));
        assert!(unused_folder(&root, "My Game", Some(&other)));
        assert!(unused_folder(&root, "Another Game", None));
        fs::write(&other, r#""AppState" { "appid" "91" "installdir" "My Game" "InstallDir" "Another Game" }"#).unwrap();
        assert!(!unused_folder(&root, "Another Game", None));
        fs::write(&other, r#""AppState" { "appid" "91" "installdir" "My Game" "#).unwrap();
        assert!(!unused_folder(&root, "Another Game", None));
        let temp = root.join("temp");
        fs::create_dir(&temp).unwrap();
        let patch = temp.join("state_91_41.patch");
        fs::write(&patch, b"keep").unwrap();
        assert!(!no_patches(&root, 91));
        assert!(no_patches(&root, 9));
        fs::remove_file(patch).unwrap();
        fs::remove_dir(temp).unwrap();
        let downloading = root.join("downloading");
        fs::create_dir(&downloading).unwrap();
        let patch = downloading.join("state_91_41.patch");
        fs::write(&patch, b"keep").unwrap();
        assert!(!no_patches(&root, 91));
        assert!(no_patches(&root, 9));
        fs::remove_file(patch).unwrap();
        fs::remove_dir(downloading).unwrap();
        fs::remove_file(other).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn only_a_recent_uninstall_extends_the_confirmation_window() {
        let wait = |now, last| keep_confirming(Duration::from_secs(now), Duration::from_secs(last));
        assert!(wait(24, 0));
        assert!(!wait(25, 0));
        assert!(wait(324, 300));
        assert!(!wait(325, 300));
        assert!(wait(599, 599));
        assert!(!wait(600, 599));
    }

    #[test]
    fn workshop_content_on_a_previous_volume_is_never_owned() {
        let root = std::env::temp_dir().join(format!("aster-fresh-workshop-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let other = root.join("steamapps");
        let w = other.join("workshop");
        assert!(!workshop_clear(&other, 91));
        fs::create_dir(&other).unwrap();
        assert!(workshop_clear(&other, 91));
        fs::create_dir(&w).unwrap();
        for base in ["content", "downloads", "temp"] {
            let parent = w.join(base);
            let dir = parent.join("91");
            fs::create_dir(&parent).unwrap();
            fs::create_dir(&dir).unwrap();
            assert!(!workshop_clear(&other, 91));
            assert!(workshop_clear(&other, 9));
            fs::remove_dir(dir).unwrap();
            fs::remove_dir(parent).unwrap();
        }
        let acf = w.join("appworkshop_91.acf");
        fs::write(&acf, b"keep").unwrap();
        assert!(!workshop_clear(&other, 91));
        assert!(workshop_clear(&other, 92));
        assert_eq!(fs::read(&acf).unwrap(), b"keep");
        fs::remove_file(acf).unwrap();
        fs::remove_dir(w).unwrap();
        fs::remove_dir(other).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn no_claim_for_a_passive_download_and_no_concurrent_resume() {
        let id = u32::MAX - 30;
        assert!(!cancelable(id));
        assert!(tauri::async_runtime::block_on(request(id)).is_err());
        let held = control(id).unwrap();
        assert!(control(id).is_err());
        assert!(control(id - 1).is_ok());
        drop(held);
        assert!(control(id).is_ok());
    }
}
