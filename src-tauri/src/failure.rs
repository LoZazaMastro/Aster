//! Failures with a stable code next to the message the player reads.
//!
//! The message stays exactly what it was (the UI translates it with t()), while decisions
//! such as "retry later", "this was a cancel" or "ask to sign in again" look at the code.
//! Logs carry the code too, as a leading `[area.reason]`, so a line can be found and
//! counted without guessing at wording that may change.

use std::borrow::Cow;
use std::fmt;

// One stable name per reason. Codes are part of the log and of the install events the
// renderer receives: rename one only together with every reader (src/storeInstall.ts).
macro_rules! codes {
    ($($name:ident => $text:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub(crate) enum Code { $($name,)* }

        impl Code {
            #[cfg(test)]
            const ALL: &'static [Code] = &[$(Code::$name,)*];

            pub(crate) const fn as_str(self) -> &'static str {
                match self { $(Code::$name => $text,)* }
            }
        }
    };
}

codes! {
    // A message that has no code of its own yet.
    Unclassified => "unclassified",

    LaunchFailed => "launch.failed",
    LaunchPreparationFailed => "launch.preparation_failed",
    LaunchEpicBlocked => "launch.epic_blocked",

    StoreCanceled => "store.canceled",
    StoreSignInNeeded => "store.sign_in_needed",
    StoreUpdateWriteFailed => "store.update_write_failed",
    StoreInstallFailed => "store.install_failed",
    StoreUpdateFailed => "store.update_failed",
    StoreCleanupFailed => "store.cleanup_failed",
    // A game language changed from Properties (game_language.rs).
    StoreLanguageUnavailable => "store.language_unavailable",
    // The download is whole but the program the store names isn't in it: the files stay and the
    // player retries or points at the program (store_game_operations.rs).
    StoreProgramMissing => "store.program_missing",
    // This one game already has an install, update, move or removal under way.
    StoreGameBusy => "store.game_busy",
    // A registry row whose folder or Aster mark is gone, dropped so the game can be installed again.
    StoreOrphanRecordRemoved => "store.orphan_record_removed",
    // Copies an update or a removal retired, deleted later because something still held them.
    StoreRetiredCopyRemoved => "store.retired_copy_removed",
    StoreRetiredCopyKept => "store.retired_copy_kept",

    EpicUnavailable => "epic.unavailable",
    EpicSignInAgain => "epic.sign_in_again",
    EpicLinkRequired => "epic.link_required",
    EpicNetwork => "epic.network",
    EpicWriteFailed => "epic.write_failed",
    EpicVerificationFailed => "epic.verification_failed",
    EpicNoDownload => "epic.no_download",
    EpicCatalogMissing => "epic.catalog_missing",
    EpicAchievementsUnavailable => "epic.achievements_unavailable",
    EpicAchievementsRefused => "epic.achievements_refused",
    EpicRefreshFailed => "epic.refresh_failed",
    EpicSaveFailed => "epic.save_failed",
    // The DLC list of an Epic game and what it installs (epic_dlc.rs).
    EpicDlcUnavailable => "epic.dlc_unavailable",

    GogUnavailable => "gog.unavailable",
    GogSignInAgain => "gog.sign_in_again",
    GogLinkRequired => "gog.link_required",
    GogNetwork => "gog.network",
    GogWriteFailed => "gog.write_failed",
    GogVerificationFailed => "gog.verification_failed",
    GogNoDownload => "gog.no_download",
    // A GOG game's own box with only OK, closed by Aster while the game runs (gog_dialog.rs).
    GogDialogClosed => "gog.dialog_closed",
    GogDialogUnreachable => "gog.dialog_unreachable",
    GogDialogStuck => "gog.dialog_stuck",
    // The box Aster closed was the game reporting an error (error icon), not a plain notice.
    GogDialogError => "gog.dialog_error",
    // A request to re-register a moved GOG game that the elevated side refused (gog_move.rs).
    GogMoveRefused => "gog.move_refused",

    // Ubisoft games Aster installs itself (ubisoft_direct/, store_ubisoft.rs).
    UbisoftUnavailable => "ubisoft.unavailable",
    UbisoftSignInAgain => "ubisoft.sign_in_again",
    UbisoftClientRunning => "ubisoft.client_running",
    UbisoftNetwork => "ubisoft.network",
    UbisoftNotOwned => "ubisoft.not_owned",
    UbisoftNoDownload => "ubisoft.no_download",
    UbisoftWriteFailed => "ubisoft.write_failed",
    UbisoftVerificationFailed => "ubisoft.verification_failed",
    UbisoftVerifyFailed => "ubisoft.verify_failed",
    UbisoftConnectRecordUnavailable => "ubisoft.connect_record_unavailable",
    UbisoftConnectRecordFailed => "ubisoft.connect_record_failed",
    // The drive has no room for the download, found before its first byte.
    UbisoftNoSpace => "ubisoft.no_space",
    // The files an interrupted update set aside couldn't all go back yet; tried again next time.
    UbisoftUpdateRestoreFailed => "ubisoft.update_restore_failed",

    // Battle.net games, installed and updated by Battle.net itself while Aster follows the
    // Agent's record (external_installs.rs, battlenet_agent.rs).
    BattlenetClientMissing => "battlenet.client_missing",
    BattlenetRecordMissing => "battlenet.record_missing",
    BattlenetOpenFailed => "battlenet.open_failed",
    BattlenetUpdateUnconfirmed => "battlenet.update_unconfirmed",
    BattlenetMonitorExpired => "battlenet.monitor_expired",

    // EA games updated by the EA app while Aster watches the installed version (external_installs.rs).
    EaClientMissing => "ea.client_missing",
    EaOpenFailed => "ea.open_failed",
    EaUpdateUnconfirmed => "ea.update_unconfirmed",
    // The game was started while its update was still being followed.
    EaGameStarted => "ea.game_started",
    // The EA app was closed, or never came up, before the new version was installed.
    EaClientClosed => "ea.client_closed",

    AmazonUnavailable => "amazon.unavailable",
    AmazonSignIn => "amazon.sign_in",
    AmazonCollectionUnavailable => "amazon.collection_unavailable",
    AmazonSignInRequired => "amazon.sign_in_required",

    XboxInstallFailed => "xbox.install_failed",
    XboxNotInstalled => "xbox.not_installed",
    XboxAccountRefused => "xbox.account_refused",
    XboxInventoryFallback => "xbox.inventory_fallback",
    // The Store's own command line, asked when Windows' installer API won't start a job (store_cli.rs).
    XboxStoreCliFailed => "xbox.store_cli_failed",
    // An update asked for a game Windows already has at its newest version: a normal end, not a failure.
    XboxAlreadyUpToDate => "xbox.already_up_to_date",
    // An add-on of an Xbox game the Store didn't install (xbox_dlc.rs).
    XboxDlcUnavailable => "xbox.dlc_unavailable",

    // Steam transfers. The diagnostic report keeps its own older names for the same reasons.
    SteamBusy => "steam.busy",
    SteamNoLibrary => "steam.no_library",
    SteamDiskFull => "steam.disk_full",
    SteamConfirmationRequired => "steam.confirmation_required",
    SteamClientUnavailable => "steam.client_unavailable",
    SteamAccountChanged => "steam.account_changed",
    SteamGameUnavailable => "steam.game_unavailable",
    SteamLicenseUnverified => "steam.license_unverified",
    SteamLicenseRevoked => "steam.license_revoked",
    // A licence Aster couldn't show (its text didn't download): Steam's own window asks instead.
    SteamLicenseLeftToSteam => "steam.license_left_to_steam",
    SteamInstallUnconfirmed => "steam.install_unconfirmed",
    SteamUpdateUnconfirmed => "steam.update_unconfirmed",
    SteamTransferLost => "steam.transfer_lost",
    SteamControlUnavailable => "steam.control_unavailable",
    SteamInstallPathUnverified => "steam.install_path_unverified",
    SteamResidueUnverified => "steam.residue_unverified",
    SteamDirectDownloadIncomplete => "steam.direct_download_incomplete",
    SteamDirectRecordMissing => "steam.direct_record_missing",
    SteamDirectDeclined => "steam.direct_declined",
    SteamDirectCheckFailed => "steam.direct_check_failed",
    SteamDirectUpdateFailed => "steam.direct_update_failed",
    SteamDirectVerifyFailed => "steam.direct_verify_failed",
    SteamDirectLanguageFailed => "steam.direct_language_failed",
    // An owned DLC installed from the game's DLC list (steam_dlc.rs, aurelia_library.rs).
    SteamDirectDlcFailed => "steam.direct_dlc_failed",
    SteamDlcUnavailable => "steam.dlc_unavailable",
    SteamDirectMoveFailed => "steam.direct_move_failed",
    SteamDirectUninstallFailed => "steam.direct_uninstall_failed",
    SteamRestartFailed => "steam.restart_failed",
    SteamClientVerifyFailed => "steam.client_verify_failed",
    SteamLibraryCreateFailed => "steam.library_create_failed",
    SteamPromptUnanswered => "steam.prompt_unanswered",
    // A plain Steam notice answered by Aster while Steam showed its launch notices (steam_dialog_frame.rs).
    SteamNoticeAnswered => "steam.notice_answered",

    EmulatorBusy => "emulator.busy",
    EmulatorDownloadInterrupted => "emulator.download_interrupted",
    EmulatorUpdateFailed => "emulator.update_failed",
    EmulatorExtractionFailed => "emulator.extraction_failed",
    EmulatorCleanupFailed => "emulator.cleanup_failed",
    EmulatorSetupFailed => "emulator.setup_failed",
    // An update the player stopped from the activity menu; it is offered again at the next start.
    EmulatorUpdateCancelled => "emulator.update_cancelled",

    // Original Xbox games moving from xemu to xbased (xbased_setup.rs).
    XbasedMigrationWaiting => "xbased.migration_waiting",
    XbasedFileNotCopied => "xbased.file_not_copied",
    // The patches xbased ships, turned on per game for the screen (xbased_game_improvements.rs).
    XbasedPatchesFailed => "xbased.patches_failed",

    BiosMismatch => "bios.mismatch",

    // A PS button binding chosen inside RPCS3, cleared so Home stays Aster's (rpcs3_pads.rs).
    Rpcs3PsButtonCleared => "rpcs3.ps_button_cleared",

    SgdbKeyRejected => "sgdb.key_rejected",
    SgdbRateLimited => "sgdb.rate_limited",
    SgdbUnreachable => "sgdb.unreachable",
    SgdbInvalidResponse => "sgdb.invalid_response",
    ArtworkHttp => "artwork.http",

    // A store game's page that ends without a description (metadata_sources.rs): no catalog has a
    // game by that title, a catalog couldn't be read, or one took too long to answer.
    DetailsNoMatch => "details.no_match",
    DetailsSourceFailed => "details.source_failed",
    DetailsTimeout => "details.timeout",

    XeniaTitleUnidentified => "xenia.title_unidentified",
    XeniaNoProfile => "xenia.no_profile",
    XeniaMultipleProfiles => "xenia.multiple_profiles",
    XeniaNotSaved => "xenia.not_saved",
    XeniaInvalidData => "xenia.invalid_data",

    TexturesInterrupted => "textures.interrupted",
    TexturesUnreachable => "textures.unreachable",
    TexturesThrottled => "textures.throttled",
    TexturesFileUnavailable => "textures.file_unavailable",

    YoutubeUnavailable => "youtube.unavailable",
    YoutubeVerification => "youtube.verification",
    YoutubeSearchFailed => "youtube.search_failed",
    YoutubeRateLimited => "youtube.rate_limited",

    StremioExchangeFailed => "stremio.exchange_failed",

    ShellExplorerHeld => "shell.explorer_held",
    ShellExplorerRestarted => "shell.explorer_restarted",
    ShellDesktopNotRestored => "shell.desktop_not_restored",

    // The signed controller helper for administrator windows (ui_access.rs).
    UiAccessLaunchFailed => "uiaccess.launch_failed",
    UiAccessMissing => "uiaccess.missing",
    UiAccessAppPadUnavailable => "uiaccess.app_pad_unavailable",
    UiAccessAppPadEnded => "uiaccess.app_pad_ended",
    UiAccessAppPadGivenUp => "uiaccess.app_pad_given_up",

    // The setup's elevated task, allowed only where administrators alone can change Aster (install_trust.rs).
    SetupTaskRemoved => "setup_task.removed",
    SetupTaskRemovalWaiting => "setup_task.removal_waiting",

    // Windows Aster opens stay maximized (window_maximizer.rs).
    WindowKeepsOwnSize => "window.keeps_own_size",
    WindowMaximizerUnavailable => "window.maximizer_unavailable",

    // Aster's own animations, whatever Windows says (motion.rs).
    MotionNotApplied => "motion.not_applied",

    // The player's choice between this PC's saves and the cloud's (save_conflict.rs).
    SaveConflictAsked => "saves.conflict_asked",
    SaveConflictKeptLocal => "saves.kept_local",
    SaveConflictKeptCloud => "saves.kept_cloud",
    SaveConflictCanceled => "saves.conflict_canceled",
    SaveConflictChanged => "saves.conflict_changed",
    SaveConflictFailed => "saves.conflict_failed",
    SaveBackupKept => "saves.backup_kept",
    SaveBackupFailed => "saves.backup_failed",
    // Steam lists saves for the game and none of them could be read on this PC: nothing to keep a copy of.
    SaveBackupUnreachable => "saves.backup_unreachable",
    // A Steam save chosen before the launch, and Steam's own window answered with it (save_conflict_steam.rs).
    SteamSaveChosen => "saves.steam_chosen",
    SteamSaveAnswered => "saves.steam_answered",
    // The game started and Steam never opened its conflict window: the choice made before the launch went unused.
    SteamSaveUnused => "saves.steam_unused",
    // The player confirmed the choice knowing the overwritten copy couldn't be kept.
    SteamSaveWithoutCopy => "saves.steam_without_copy",

    // Audio devices that come and go while Aster runs (audio_devices.rs).
    AudioWatchUnavailable => "audio.watch_unavailable",
    AudioRestoreFailed => "audio.restore_failed",

    // WebView2 processes that failed (crash_watch.rs), told apart as Microsoft's
    // process-related events page does: who exited and what it takes to recover.
    WebviewBrowserExited => "webview.browser_exited",
    WebviewRendererExited => "webview.renderer_exited",
    WebviewRendererUnresponsive => "webview.renderer_unresponsive",
    WebviewFrameExited => "webview.frame_exited",
    WebviewGpuExited => "webview.gpu_exited",
    WebviewHelperExited => "webview.helper_exited",
    WebviewRecreated => "webview.recreated",

    // The whole track list of a Spotify playlist, album or artist (spotify_tracklist.rs).
    SpotifyTracksNoSession => "spotify.tracks_no_session",
    SpotifyTracksUnavailable => "spotify.tracks_unavailable",
    SpotifyTracksIncomplete => "spotify.tracks_incomplete",

    // Library readers (library/): one bad record, or a whole store that could not be read.
    LibraryRecordSkipped => "library.record_skipped",
    LibraryStoreUnreadable => "library.store_unreadable",

    // Games moved between drives by Aster itself (store_game_move.rs).
    MoveFileInUse => "move.file_in_use",
    MoveCopyFailed => "move.copy_failed",
    MoveCopyFallback => "move.copy_fallback",
}

impl Code {
    /// The code shown to the renderer; nothing for messages that have none yet.
    pub(crate) fn published(self) -> Option<&'static str> {
        (self != Code::Unclassified).then(|| self.as_str())
    }

    /// The code itself, or `fallback` when the message has none yet, for log lines.
    pub(crate) fn or(self, fallback: Code) -> Code {
        if self == Code::Unclassified { fallback } else { self }
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.as_str()) }
}

/// A failure: its code, the HTTP status behind it when there was one, and the message.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) code: Code,
    pub(crate) http: Option<u16>,
    message: Cow<'static, str>,
}

impl Failure {
    pub(crate) const fn fixed(code: Code, message: &'static str) -> Self {
        Self { code, http: None, message: Cow::Borrowed(message) }
    }

    pub(crate) fn new(code: Code, message: impl Into<Cow<'static, str>>) -> Self {
        Self { code, http: None, message: message.into() }
    }

    pub(crate) fn with_http(mut self, status: u16) -> Self {
        self.http = Some(status);
        self
    }

    /// A store transfer stopped by the player. The message was always "canceled".
    pub(crate) const fn canceled() -> Self { Self::fixed(Code::StoreCanceled, "canceled") }

    pub(crate) fn is(&self, code: Code) -> bool { self.code == code }

    pub(crate) fn message(&self) -> &str { &self.message }

    pub(crate) fn into_message(self) -> String { self.message.into_owned() }
}

// Debug prints like the String it replaces, so existing log lines stay identical.
impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { fmt::Debug::fmt(self.message(), f) }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.message()) }
}

impl std::error::Error for Failure {}

impl From<String> for Failure {
    fn from(message: String) -> Self { Self::new(Code::Unclassified, message) }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self { Self::new(Code::Unclassified, message.to_owned()) }
}

/// Tauri commands and older helpers still return plain strings: the player sees the same text.
impl From<Failure> for String {
    fn from(failure: Failure) -> Self { failure.into_message() }
}

/// Writes one log line that starts with the code, e.g. `[epic.network] install epic:x failed: ...`.
pub(crate) fn log(level: &str, code: Code, message: &str) {
    crate::log::write(level, &format!("[{code}] {message}"));
}

pub(crate) fn warn(code: Code, message: &str) { log("WARN", code, message); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_reads_like_the_string_it_replaces() {
        let failure = Failure::fixed(Code::EpicNetwork, "Epic didn't answer").with_http(503);
        assert_eq!(failure.to_string(), "Epic didn't answer");
        assert_eq!(format!("{failure:?}"), format!("{:?}", "Epic didn't answer"));
        assert_eq!(String::from(failure.clone()), "Epic didn't answer");
        assert_eq!((failure.code, failure.http), (Code::EpicNetwork, Some(503)));
        let plain: Failure = "Something else".into();
        assert!(plain.is(Code::Unclassified) && plain.code.published().is_none());
        assert_eq!(Failure::canceled().message(), "canceled");
        assert_eq!(Code::Unclassified.or(Code::StoreCanceled), Code::StoreCanceled);
        assert_eq!(Code::EpicNetwork.or(Code::StoreCanceled), Code::EpicNetwork);
    }

    #[test]
    fn codes_are_unique_lowercase_and_dotted() {
        let names: std::collections::HashSet<_> = Code::ALL.iter().map(|code| code.as_str()).collect();
        assert_eq!(names.len(), Code::ALL.len());
        for name in names {
            assert!(name.bytes().all(|b| b.is_ascii_lowercase() || b == b'.' || b == b'_'), "{name}");
            assert!(name == "unclassified" || name.split('.').count() == 2, "{name}");
        }
    }
}
