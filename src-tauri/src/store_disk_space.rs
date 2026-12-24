//! Coordinate disk checks across independent provider queues. A reservation
//! is owned by the transfer, including when its destination is an update stage.
use super::{fits, free_bytes, BAD, NO_ROOM};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};

#[derive(Default)]
struct Volume {
    admission: Arc<tokio::sync::Mutex<()>>,
    claims: Mutex<Vec<Weak<Plan>>>,
}

static VOLUMES: LazyLock<Mutex<HashMap<String, Weak<Volume>>>> = LazyLock::new(Default::default);

fn volume(key: String) -> Arc<Volume> {
    let mut volumes = VOLUMES.lock().unwrap_or_else(|e| e.into_inner());
    volumes.retain(|_, entry| entry.strong_count() != 0);
    if let Some(found) = volumes.get(&key).and_then(Weak::upgrade) { return found; }
    let fresh = Arc::new(Volume::default());
    volumes.insert(key, Arc::downgrade(&fresh));
    fresh
}

#[cfg(windows)]
fn volume_key(dir: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeNameForVolumeMountPointW, GetVolumePathNameW};
    if !dir.is_absolute() { return None; }
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut mount = vec![0u16; 32768];
    if unsafe { GetVolumePathNameW(wide.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) } == 0 { return None; }
    let mut guid = [0u16; 64];
    let key = if unsafe { GetVolumeNameForVolumeMountPointW(mount.as_ptr(), guid.as_mut_ptr(), guid.len() as u32) } == 0 {
        mount.as_slice()
    } else { guid.as_slice() };
    let end = key.iter().position(|ch| *ch == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&key[..end]).to_uppercase())
}

#[cfg(not(windows))]
fn volume_key(_: &Path) -> Option<String> { None }

struct Plan {
    destination: Option<PathBuf>,
    bytes: u64,
}

pub(crate) struct Reservation {
    _volume: Arc<Volume>,
    _plan: Arc<Plan>,
}

impl Volume {
    fn hold(self: &Arc<Self>, destination: Option<PathBuf>, bytes: u64) -> Reservation {
        let plan = Arc::new(Plan { destination, bytes });
        let mut claims = self.claims.lock().unwrap_or_else(|e| e.into_inner());
        claims.retain(|old| old.strong_count() != 0);
        claims.push(Arc::downgrade(&plan));
        Reservation { _volume: self.clone(), _plan: plan }
    }

    fn remaining(&self) -> u64 {
        self.balance(occupied)
    }

    fn balance(&self, credit: fn(&Path) -> u64) -> u64 {
        // Never hold the list lock while walking another installation.
        let plans = self.claims.lock().unwrap_or_else(|e| e.into_inner()).clone();
        plans.into_iter().fold(0u64, |sum, entry| {
            let Some(plan) = entry.upgrade() else { return sum };
            let left = plan.bytes.saturating_sub(plan.destination.as_deref().map_or(0, credit));
            drop(plan);
            if entry.strong_count() == 0 { sum } else { sum.saturating_add(left) }
        })
    }
}

/// Credit only ordinary files in this transfer's own directory. A sparse
/// reservation, compressed file or junction may not occupy its logical size.
fn occupied(dir: &Path) -> u64 {
    count_files(dir, false)
}

// Directory listings are fast on Windows, but the cached size can be out
// of date. Only the picker uses this estimate. Admission reads each file.
pub(super) fn estimate(dir: &Path) -> u64 {
    count_files(dir, true)
}

fn count_files(dir: &Path, preview: bool) -> u64 {
    // Steam stages in a nested library folder. Never credit another volume
    // reached by a redirected intermediate directory.
    for parent in dir.ancestors().skip(1).take(2) {
        if !super::ordinary(parent) { return 0; }
    }
    let mut pending = vec![dir.to_owned()];
    let mut total = 0u64;
    while let Some(path) = pending.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if crate::replaced_media::reparse_point(&meta) || !meta.is_dir() { continue; }
        let Ok(entries) = fs::read_dir(path) else { continue };
        for entry in entries.flatten() {
            let info = if preview { entry.metadata() } else { fs::symlink_metadata(entry.path()) };
            let Ok(info) = info else { continue };
            if crate::replaced_media::reparse_point(&info) { continue; }
            if info.is_dir() {
                pending.push(entry.path());
            } else if info.is_file() {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_SPARSE_FILE};
                    if info.file_attributes() & (FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE) != 0 { continue; }
                }
                total = total.saturating_add(info.len());
            }
        }
    }
    total
}

pub(crate) fn available(dir: &Path, provider: Option<u64>) -> Option<u64> {
    let reserved = volume_key(dir).map_or(0, |key| volume(key).balance(estimate));
    available_bytes(free_bytes(dir), provider, reserved)
}

fn available_bytes(local: Option<u64>, provider: Option<u64>, reserved: u64) -> Option<u64> {
    let free = match (local, provider) {
        (Some(a), Some(b)) => a.min(b),
        (value, None) | (None, value) => value?,
    };
    Some(free.saturating_sub(reserved))
}

pub(crate) struct Admission {
    volume: Arc<Volume>,
    _guard: tokio::sync::OwnedMutexGuard<()>,
    pub(crate) free: Option<u64>,
    pub(crate) reserved: u64,
}

impl Admission {
    // Drop the per-volume gate before any user decision or transfer.
    pub(crate) fn reserve(self, destination: Option<PathBuf>, bytes: u64) -> Reservation {
        self.volume.hold(destination, bytes)
    }
}

pub(crate) async fn begin(dir: &Path) -> Result<Admission, String> {
    admit(dir, None).await
}

async fn admit(dir: &Path, size: Option<u64>) -> Result<Admission, String> {
    let path = dir.to_owned();
    let key = tauri::async_runtime::spawn_blocking(move || volume_key(&path)).await
        .ok().flatten().ok_or(BAD)?;
    let owner = volume(key.clone());
    let guard = owner.admission.clone().lock_owned().await;
    let path = dir.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        // A managed install with room for all outstanding plans at their
        // full size needs no file credit. Steam supplies its size later.
        let full = size.and_then(|bytes| {
            let reserved = owner.balance(|_| 0);
            let free = free_bytes(&path);
            sufficient(free, reserved, 0, bytes).ok().map(|_| (reserved, free))
        });
        let (reserved, free) = if let Some(budget) = full {
            budget
        } else {
            let reserved = owner.remaining();
            let existing = size.map_or(0, |_| occupied(&path));
            // Other downloads may write while files are measured. Read the
            // caller's available quota last, never before taking the snapshot.
            let free = free_bytes(&path);
            if let Some(bytes) = size { sufficient(free, reserved, existing, bytes)?; }
            (reserved, free)
        };
        if volume_key(&path).as_ref() != Some(&key) { return Err(BAD.to_string()); }
        Ok(Admission { volume: owner, _guard: guard, free, reserved })
    }).await.map_err(|_| BAD)?
}

fn sufficient(free: Option<u64>, reserved: u64, existing: u64, bytes: u64) -> Result<(), String> {
    let usable = free.ok_or(BAD)?.saturating_sub(reserved);
    if fits(usable.saturating_add(existing.min(bytes)), bytes) { Ok(()) } else { Err(NO_ROOM.into()) }
}

pub(crate) async fn ensure_space(dir: &Path, bytes: u64) -> Result<Reservation, String> {
    #[cfg(windows)]
    {
        let budget = admit(dir, Some(bytes)).await?;
        Ok(budget.reserve(Some(dir.to_owned()), bytes))
    }
    #[cfg(not(windows))]
    { Ok(volume(String::new()).hold(Some(dir.to_owned()), bytes)) }
}

/// Room for `missing` more bytes in a folder whose other files stay.
pub(crate) async fn ensure_space_beside(dir: &Path, missing: u64) -> Result<Reservation, String> {
    let path = dir.to_owned();
    let held = tauri::async_runtime::spawn_blocking(move || occupied(&path)).await.map_err(|_| BAD)?;
    ensure_space(dir, held.saturating_add(missing)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    const GB: u64 = 1 << 30;

    #[test]
    fn concurrent_installations_own_their_space_until_released() {
        let first = volume("sample-a".into());
        let next = volume("sample-a".into());
        let other = volume("sample-b".into());
        let claim = first.hold(None, 40 * GB);
        assert!(sufficient(Some(100 * GB), next.remaining(), 0, 40 * GB).is_ok());
        let second = next.hold(None, 40 * GB);
        assert_eq!(sufficient(Some(100 * GB), first.remaining(), 0, 40 * GB), Err(NO_ROOM.into()));
        assert_eq!(other.remaining(), 0);
        drop(claim);
        assert_eq!(next.remaining(), 40 * GB);
        drop(second);
        assert_eq!(next.remaining(), 0);
    }

    #[test]
    fn full_plans_never_need_more_room_than_their_upper_bound() {
        let disk = volume("no-credit".into());
        let plan = disk.hold(Some(PathBuf::from("sample")), 13 * GB);
        let other = disk.hold(None, 3 * GB);
        assert_eq!(disk.balance(|_| 0), 16 * GB);
        assert_eq!(disk.balance(|_| 5 * GB), 11 * GB);
        assert_eq!(disk.balance(|_| u64::MAX), 3 * GB);
        assert_eq!(sufficient(Some(20 * GB), disk.balance(|_| 0), 0, 5 * GB), Err(NO_ROOM.into()));
        assert!(sufficient(Some(20 * GB), disk.balance(|_| 5 * GB), 0, 5 * GB).is_ok());
        drop((plan, other));
        assert_eq!(disk.balance(|_| 0), 0);
    }

    #[test]
    fn space_checks_distinguish_unknown_quotas_from_full_disks() {
        assert_eq!(available_bytes(None, None, 100), None);
        assert_eq!(available_bytes(Some(50), Some(80), 20), Some(30));
        assert_eq!(available_bytes(None, Some(80), 20), Some(60));
        assert_eq!(available_bytes(Some(50), None, 90), Some(0));
        assert_eq!(sufficient(None, 0, 0, GB), Err(BAD.into()));
        assert_eq!(sufficient(Some(0), 0, 4 * GB, GB), Err(NO_ROOM.into()));
        assert!(sufficient(Some(GB), 0, GB / 2, GB).is_ok());
        assert!(sufficient(Some(u64::MAX), 0, 0, u64::MAX).is_err());
    }

    #[test]
    fn update_stage_counts_only_its_own_bytes() {
        let dir = std::env::temp_dir().join(format!("aster-update-reservation-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let stage = dir.join("stage");
        fs::create_dir(&stage).unwrap();
        fs::write(dir.join("installed"), [0; 1024]).unwrap();
        let disk = volume("sample-stage".into());
        let plan = disk.hold(Some(stage.clone()), 2048);
        assert_eq!(disk.remaining(), 2048);
        fs::write(stage.join("partial"), [1; 512]).unwrap();
        let credited = occupied(&stage);
        // A temporary folder kept compressed by Windows is never credited; any other counts the whole file.
        #[cfg(windows)]
        let squeezed = {
            use std::os::windows::fs::MetadataExt;
            fs::metadata(stage.join("partial")).unwrap().file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_COMPRESSED != 0
        };
        #[cfg(not(windows))]
        let squeezed = false;
        assert_eq!(credited, if squeezed { 0 } else { 512 });
        assert_eq!(disk.remaining(), 2048 - credited);
        drop(plan);
        assert_eq!(disk.remaining(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn ordinary_folders_on_one_volume_share_a_budget() {
        let dir = std::env::temp_dir().join(format!("aster-volume-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("nested")).unwrap();
        assert_eq!(volume_key(&dir).unwrap(), volume_key(&dir.join("nested")).unwrap());
        assert!(volume_key(Path::new("not-absolute")).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
