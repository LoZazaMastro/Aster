//! External launchers own their confirmation dialogs. Opening a client, observing a
//! complete installation and confirming removal are three distinct transitions.
use crate::library::ExternalInstall;
use std::path::Path;
use std::time::Duration;

const LAUNCHER_CONFIRMATION_WAIT: Duration = Duration::from_secs(120);

/// A launcher can remain open without confirming that it is handling this title.
pub(crate) fn launcher_wait_expired(signal: &ExternalInstall, elapsed: Duration) -> bool {
    matches!(signal, ExternalInstall::Unknown) && elapsed >= LAUNCHER_CONFIRMATION_WAIT
}

pub(crate) fn install_event(
    signal: ExternalInstall,
    expired: bool,
    ticket_current: bool,
) -> &'static str {
    if !ticket_current {
        return "untracked";
    }
    match signal {
        ExternalInstall::Complete => "done",
        _ if expired => "untracked",
        ExternalInstall::Incomplete => "installing",
        ExternalInstall::Unknown => "client",
    }
}

/// Report a removal only after a marker present at the start disappeared and
/// the native inventory no longer reports a playable installation. An unavailable
/// drive or a failed read is not evidence of a removal.
pub(crate) fn removed(
    volume_available: bool,
    marker: &Path,
    registration_absent: bool,
    playable: bool,
) -> bool {
    volume_available
        && !playable
        && (matches!(marker.try_exists(), Ok(false)) || registration_absent)
}

/// A client may create the Ubisoft directory and registration while downloading.
/// Require a game executable too, disregarding installers, tools and patch data.
pub(crate) fn ubisoft_payload(root: &Path) -> bool {
    let mut folders = vec![(root.to_path_buf(), 0)];
    let mut scanned = 0;
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = folder.read_dir() else {
            continue;
        };
        for entry in entries.flatten() {
            scanned += 1;
            if scanned > 20000 {
                return false;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if kind.is_dir()
                && depth < 4
                && !matches!(
                    name.as_str(),
                    "__installer"
                        | "_commonredist"
                        | "redist"
                        | "support"
                        | "installer"
                        | "cache"
                        | "download"
                        | "downloads"
                        | "easyanticheat"
                        | "battleye"
                        | "tools"
                )
            {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if entry
                        .metadata()
                        .map_or(true, |m| m.file_attributes() & 0x400 != 0)
                    {
                        continue;
                    }
                }
                folders.push((path, depth + 1))
            } else if kind.is_file()
                && name.ends_with(".exe")
                && ![
                    "setup",
                    "install",
                    "unins",
                    "patch",
                    "crash",
                    "report",
                    "vcredist",
                    "prereq",
                    "directx",
                    "dxsetup",
                    "updater",
                    "unrealcef",
                ]
                .iter()
                .any(|s| name.contains(s))
                && entry.metadata().is_ok_and(|meta| meta.len() > 0)
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "aster-lifecycle-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn launcher_wait_only_expires_without_installation_evidence() {
        assert!(!launcher_wait_expired(&ExternalInstall::Unknown, Duration::from_secs(119)));
        assert!(launcher_wait_expired(&ExternalInstall::Unknown, Duration::from_secs(120)));
        assert!(!launcher_wait_expired(&ExternalInstall::Incomplete, Duration::from_secs(999)));
        assert!(!launcher_wait_expired(&ExternalInstall::Complete, Duration::from_secs(999)));
    }

    #[test]
    fn cancelled_or_expired_install_never_completes() {
        assert_eq!(
            install_event(ExternalInstall::Unknown, false, true),
            "client"
        );
        assert_eq!(
            install_event(ExternalInstall::Incomplete, false, true),
            "installing"
        );
        assert_eq!(
            install_event(ExternalInstall::Unknown, true, true),
            "untracked"
        );
        assert_eq!(
            install_event(ExternalInstall::Complete, false, false),
            "untracked"
        );
    }
    #[test]
    fn ubisoft_open_partial_complete_cancel_removal_and_real_removal() {
        let fixture = Folder::new();
        let game = fixture.0.join("Game");
        let signal = || {
            if !game.is_dir() {
                ExternalInstall::Unknown
            } else if !ubisoft_payload(&game) {
                ExternalInstall::Incomplete
            } else {
                ExternalInstall::Complete
            }
        };
        assert_eq!(install_event(signal(), false, true), "client");
        fs::create_dir_all(game.join("support")).unwrap();
        fs::write(game.join("support/setup.exe"), b"stub").unwrap();
        assert_eq!(install_event(signal(), false, true), "installing");
        fs::create_dir_all(game.join("bin")).unwrap();
        fs::write(game.join("bin/game.exe"), b"stub").unwrap();
        assert_eq!(install_event(signal(), false, true), "done");
        assert!(!removed(true, &game, false, true)); // player closed the removal dialog
        assert!(!removed(false, &game, true, false)); // offline drive
        fs::remove_file(game.join("bin/game.exe")).unwrap();
        assert!(!removed(true, &game, false, false)); // evidence still present
        assert!(removed(true, &game, true, false)); // client removed registration; saves remain
    }
    #[test]
    fn ea_open_cancel_disconnected_drive_and_actual_removal() {
        let fixture = Folder::new();
        let marker = fixture.0.join("installerdata.xml");
        assert_eq!(
            install_event(ExternalInstall::Unknown, false, true),
            "client"
        );
        fs::write(&marker, b"<game/>").unwrap();
        assert_eq!(
            install_event(ExternalInstall::Complete, false, true),
            "done"
        );
        assert!(!removed(true, &marker, false, true));
        assert!(!removed(true, &marker, false, false));
        fs::remove_file(&marker).unwrap();
        assert!(!removed(false, &marker, false, false));
        assert!(!removed(true, &marker, false, true));
        assert!(removed(true, &marker, false, false));
    }
}
