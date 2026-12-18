//! Where Aster keeps what it makes: one folder, `%LOCALAPPDATA%\Aster`.
//!
//! ```text
//! %LOCALAPPDATA%\Aster
//!   Data      settings (user.json, cache.json), art, themes, music, accounts: what Aster knows
//!   Cache     things Aster can make again (downscaled art)
//!   WebView   the browser profiles: Aster's own page ("main") and each sign-in (discord-web, …)
//!   Tools     programs Aster downloads for itself (yt-dlp)
//!   Logs      aster.log
//!   Games     where Aster installs Epic and Amazon games by default
//!   Legacy    folders of test builds found in AppData, kept rather than deleted
//! ```
//!
//! Local rather than Roaming: the browser profiles, caches, tools and games are large and belong
//! to this PC, and a roaming profile would copy them at every sign-in. One root keeps it one folder.
//! Earlier versions split all this between `%APPDATA%\com.lozazamastro.aster` and
//! `%LOCALAPPDATA%\com.lozazamastro.aster`: migrate.rs moves it here once. Until it can, the old
//! layout stays in use (`Paths::legacy`), so nothing looks lost for a session.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The folder's name under `%LOCALAPPDATA%`.
pub const ROOT_NAME: &str = "Aster";
/// A file at the root that says the folder is Aster's: the uninstaller deletes only a folder that has it.
pub const ROOT_MARKER: &str = ".aster-root";
/// The main window's WebView2 profile, under `WebView`.
pub const MAIN_WEBVIEW: &str = "main";
/// Profiles earlier versions kept in Roaming (the rest were in Local).
pub const ROAMING_WEBVIEWS: [&str; 3] = ["spotify-webview", "youtube-music-webview", "news-webview"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// The single root, when the unified layout is in use.
    root: Option<PathBuf>,
    data: PathBuf,
    logs: PathBuf,
    cache: PathBuf,
    tools: PathBuf,
    games: PathBuf,
    webviews: PathBuf,
    main_webview: PathBuf,
    /// Where the profiles in `ROAMING_WEBVIEWS` are, when that is not `webviews`.
    roaming_webviews: Option<PathBuf>,
    /// Files earlier versions kept loose in Local (Playnite's database locations).
    local_files: PathBuf,
    /// Other folders that may hold games Aster installed earlier: they stay where they are.
    older_games: Vec<PathBuf>,
}

impl Paths {
    /// The unified layout under `root`. `legacy_roaming` is the old Roaming folder, which keeps the
    /// games installed there.
    pub fn unified(root: &Path, legacy_roaming: Option<&Path>) -> Self {
        let data = root.join("Data");
        Paths {
            root: Some(root.to_path_buf()),
            logs: root.join("Logs"),
            cache: root.join("Cache"),
            tools: root.join("Tools"),
            games: root.join("Games"),
            webviews: root.join("WebView"),
            main_webview: root.join("WebView").join(MAIN_WEBVIEW),
            roaming_webviews: None,
            local_files: data.clone(),
            older_games: legacy_roaming.map(|r| r.join("Games")).into_iter().collect(),
            data,
        }
    }

    /// The layout of earlier versions, used for a session the migration had to postpone.
    pub fn legacy(roaming: &Path, local: &Path) -> Self {
        Paths {
            root: None,
            data: roaming.to_path_buf(),
            logs: roaming.to_path_buf(),
            cache: local.to_path_buf(),
            tools: roaming.to_path_buf(),
            games: roaming.join("Games"),
            webviews: local.to_path_buf(),
            main_webview: local.to_path_buf(),
            roaming_webviews: Some(roaming.to_path_buf()),
            local_files: local.to_path_buf(),
            older_games: Vec::new(),
        }
    }

    /// A test session with its own folder (`ASTER_DATA_DIR`): data and log at its top, as before,
    /// everything else in the same subfolders as the real layout.
    pub fn isolated(dir: &Path) -> Self {
        Paths {
            root: None,
            data: dir.to_path_buf(),
            logs: dir.to_path_buf(),
            cache: dir.join("Cache"),
            tools: dir.join("Tools"),
            games: dir.join("Games"),
            webviews: dir.join("WebView"),
            main_webview: dir.join("WebView").join(MAIN_WEBVIEW),
            roaming_webviews: None,
            local_files: dir.to_path_buf(),
            older_games: Vec::new(),
        }
    }

    pub fn root(&self) -> Option<&Path> { self.root.as_deref() }
    /// Settings and everything Aster knows: `AppState::dir()`.
    pub fn data(&self) -> &Path { &self.data }
    pub fn logs(&self) -> &Path { &self.logs }
    pub fn cache(&self) -> &Path { &self.cache }
    pub fn tools(&self) -> &Path { &self.tools }
    /// Where new Epic and Amazon installs go, then the folders earlier versions installed into.
    pub fn game_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.games.clone()];
        roots.extend(self.older_games.iter().filter(|p| **p != self.games).cloned());
        roots
    }
    pub fn local_file(&self, name: &str) -> PathBuf { self.local_files.join(name) }
    /// The main window's WebView2 profile. Every window without a profile of its own shares it.
    pub fn main_webview(&self) -> &Path { &self.main_webview }
    /// A named WebView2 profile (a sign-in that keeps its own cookies).
    pub fn webview(&self, name: &str) -> PathBuf {
        if name == MAIN_WEBVIEW { return self.main_webview.clone(); }
        match &self.roaming_webviews {
            Some(roaming) if ROAMING_WEBVIEWS.contains(&name) => roaming.join(name),
            _ => self.webviews.join(name),
        }
    }
}

static PATHS: OnceLock<Paths> = OnceLock::new();

/// Set once at startup, before anything reads or writes a file.
pub fn init(paths: Paths) {
    let _ = PATHS.set(paths);
}

/// Aster's folders. Before `init` (unit tests), a throwaway folder in the temp directory.
pub fn get() -> &'static Paths {
    PATHS.get_or_init(|| Paths::isolated(&std::env::temp_dir().join(format!("aster-paths-{}", std::process::id()))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_layout_is_one_folder() {
        let root = Path::new("/l/Aster");
        let p = Paths::unified(root, Some(Path::new("/r/com.lozazamastro.aster")));
        for dir in [p.data(), p.logs(), p.cache(), p.tools(), &p.game_roots()[0], p.main_webview()] {
            assert!(dir.starts_with(root), "{dir:?}");
        }
        assert_eq!(p.webview("discord-web"), root.join("WebView/discord-web"));
        assert_eq!(p.webview("spotify-webview"), root.join("WebView/spotify-webview"));
        assert_eq!(p.webview(MAIN_WEBVIEW), root.join("WebView/main"));
        assert_eq!(p.game_roots(), vec![root.join("Games"), PathBuf::from("/r/com.lozazamastro.aster/Games")]);
    }

    #[test]
    fn legacy_layout_matches_earlier_versions() {
        let (r, l) = (Path::new("/r/id"), Path::new("/l/id"));
        let p = Paths::legacy(r, l);
        assert_eq!(p.data(), r);
        assert_eq!(p.main_webview(), l);
        assert_eq!(p.webview("discord-web"), l.join("discord-web"));
        assert_eq!(p.webview("news-webview"), r.join("news-webview"));
        assert_eq!(p.cache().join("art-thumbs"), l.join("art-thumbs"));
        assert_eq!(p.tools().join("youtube-tools"), r.join("youtube-tools"));
        assert_eq!(p.local_file("playnite-ea-database.json"), l.join("playnite-ea-database.json"));
        assert_eq!(p.game_roots(), vec![r.join("Games")]);
    }
}
