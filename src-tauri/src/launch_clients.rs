//! External programs belonging to a particular launch. A path proves the role
//! of the image, never the age of the process or ownership of its window.
use std::{path::{Path, PathBuf}, sync::LazyLock};

use crate::{launcher::explorer_path_key, library::{reg, steam}, model::{Game, Launch}, vdf};

#[derive(Default, Debug)]
pub(super) struct Linked {
    images: Vec<String>,
    redist: Option<String>,
}

fn key(path: &Path) -> Option<String> {
    if !path.is_absolute() || path.components().any(|c| c == std::path::Component::ParentDir) { return None; }
    let path = explorer_path_key(path);
    // The launcher images are local Windows files, never network paths or streams.
    (path.as_bytes().get(1) == Some(&b':') && !path[2..].contains(':')).then_some(path)
}

fn standard(base: &str, relative: &str) -> Option<String> {
    key(&PathBuf::from(std::env::var_os(base)?).join(relative))
}

static ROCKSTAR: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut paths: Vec<_> = ["ProgramFiles", "ProgramFiles(x86)"].iter()
        .filter_map(|base| standard(base, r"Rockstar Games\Launcher\Launcher.exe")).collect();
    for location in [r"SOFTWARE\Rockstar Games\Launcher", r"SOFTWARE\WOW6432Node\Rockstar Games\Launcher"] {
        if let Some(dir) = reg::hklm_str(location, "InstallFolder") {
            if let Some(path) = key(&Path::new(&dir).join("Launcher.exe")) {
                if path.ends_with(r"\rockstar games\launcher\launcher.exe") { paths.push(path); }
            }
        }
    }
    paths
});

// SetINSTALL_ROOT from the REDlauncher package distributed with The Witcher 3.
static RED: LazyLock<Option<String>> = LazyLock::new(||
    standard("LOCALAPPDATA", r"Programs\CD Projekt RED\REDlauncher\REDlauncher.exe"));

pub(super) fn launcher_image(exe: &str) -> bool {
    let Some(path) = key(Path::new(exe)) else { return false; };
    match crate::launcher::file_name(&path) {
        "launcher.exe" => ROCKSTAR.contains(&path),
        "redlauncher.exe" => RED.as_ref() == Some(&path),
        "redprelauncher.exe" => [r"\the witcher 3\redprelauncher.exe", r"\cyberpunk 2077\redprelauncher.exe"]
            .iter().any(|end| path.ends_with(*end)),
        "playrdr2.exe" => path.ends_with(r"\red dead redemption 2\playrdr2.exe"),
        "playgtav.exe" => [r"\grand theft auto v\playgtav.exe", r"\grand theft auto v enhanced\playgtav.exe"]
            .iter().any(|end| path.ends_with(*end)),
        _ => false,
    }
}

fn uses_shared(installed: &str, id: u32, text: &str) -> bool {
    let document = vdf::parse(text);
    let Some(state) = document.get("AppState") else { return false; };
    state.str("appid").and_then(|v| v.parse().ok()) == Some(id)
        && state.str("installdir").is_some_and(|v| v.eq_ignore_ascii_case(installed))
        && state.get("SharedDepots").is_some_and(|shared| shared.entries().iter()
            .any(|(_, depot)| depot.as_str() == Some("228980")))
}

fn shared_folder(dir: &Path, id: u32) -> Option<String> {
    let apps = dir.parent()?.parent()?;
    let manifest = apps.join(format!("appmanifest_{id}.acf"));
    let meta = std::fs::symlink_metadata(&manifest).ok()?;
    if !meta.is_file() || meta.len() > 1_048_576 || crate::replaced_media::reparse_point(&meta) { return None; }
    let text = std::fs::read_to_string(manifest).ok()?;
    if !uses_shared(dir.file_name()?.to_str()?, id, &text) { return None; }
    // Steamworks Shared is frequently on a different drive from the title.
    let package = steam::manifest_path(228980)?;
    let root = package.parent()?.join(r"common\Steamworks Shared\_CommonRedist");
    Some(format!("{}\\", key(&root)?))
}

impl Linked {
    pub(super) fn new(game: &Game) -> Self {
        let mut linked = Self::default();
        if game.is_app() || game.emulation_platform.is_some() || game.source_id.starts_with("emu-") {
            return linked;
        }
        let Some(dir) = game.install_dir.as_deref().map(Path::new).filter(|dir| key(dir).is_some()) else {
            return linked;
        };
        let steam_id = match &game.launch {
            Launch::Uri { uri } => crate::launch_arguments::steam_id(game, uri)
                .filter(|&id| game.source_id.parse::<u32>() == Ok(id) && id != 0),
            _ => None,
        };
        if let Some(id) = steam_id { linked.redist = shared_folder(dir, id); }

        if matches!(steam_id, Some(1174180 | 3240220 | 271590)) ||
            dir.join(r"Redistributables\Rockstar-Games-Launcher.exe").is_file() {
            linked.images.extend(ROCKSTAR.iter().cloned());
        }
        if matches!(steam_id, Some(292030 | 1091500)) || dir.join("REDprelauncher.exe").is_file() {
            linked.images.extend(RED.iter().cloned());
        }
        if game.source == "ubisoft" || dir.join("UbisoftConnectInstaller.exe").is_file()
            || dir.join(r"GameLauncher\UbisoftConnectInstaller.exe").is_file() {
            let registered = reg::hklm_str(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher", "InstallDir");
            let standard = standard("ProgramFiles(x86)", r"Ubisoft\Ubisoft Game Launcher");
            for root in registered.into_iter().chain(standard) {
                linked.add_client(Path::new(&root), &["UbisoftConnect.exe", "upc.exe", "Uplay.exe"]);
            }
        }
        if game.source == "ea" || dir.join("EAappInstaller_installScript.vdf").is_file() {
            if let Some(root) = standard("ProgramFiles", r"Electronic Arts\EA Desktop\EA Desktop") {
                let dir = Path::new(&root);
                linked.add_client(dir, &["EADesktop.exe"]);
                // EA points this folder at a new version after each update.
                if let Ok(actual) = dir.canonicalize() { linked.add_client(&actual, &["EADesktop.exe"]); }
            }
        }
        linked
    }

    fn add_client(&mut self, root: &Path, names: &[&str]) {
        self.images.extend(names.iter().filter_map(|name| key(&root.join(name))));
    }

    pub(super) fn matches(&self, exe: &str) -> bool {
        if self.images.is_empty() && self.redist.is_none() { return false; }
        let Some(path) = key(Path::new(exe)) else { return false; };
        if self.images.contains(&path) { return true; }
        let Some(relative) = self.redist.as_ref().and_then(|dir| path.strip_prefix(dir.as_str())) else { return false; };
        let Some((family, rest)) = relative.split_once('\\') else { return false; };
        let Some((version, file)) = rest.split_once('\\') else { return false; };
        match family {
            "directx" => version == "jun2010" && file == "dxsetup.exe",
            "vcredist" => version.len() == 4 && version.bytes().all(|c| c.is_ascii_digit())
                && matches!(file, "vcredist_x86.exe" | "vcredist_x64.exe" | "vc_redist.x86.exe" | "vc_redist.x64.exe"),
            "dotnet" => matches!((version, file),
                ("3.5", "dotnetfx35.exe") | ("4.0", "dotnetfx40_full_x86_x64.exe")
                | ("4.0 client profile", "dotnetfx40_client_x86_x64.exe")
                | ("4.5.2", "ndp452-kb2901907-x86-x64-allos-enu.exe")
                | ("4.6", "ndp462-kb3151800-x86-x64-allos-enu.exe")
                | ("4.7", "ndp472-kb4054530-x86-x64-allos-enu.exe")
                | ("4.8", "ndp48-x86-x64-allos-enu.exe")),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_role_is_not_inferred_from_launcher_in_a_filename() {
        assert!(launcher_image(r"G:\SteamLibrary\steamapps\common\The Witcher 3\REDprelauncher.exe"));
        assert!(launcher_image(r"G:\Games\Red Dead Redemption 2\PlayRDR2.exe"));
        for path in [r"F:\Prince of Persia\PrinceOfPersia_Launcher.exe", r"F:\Prince of Persia\Launcher\Launcher.exe",
            r"E:\MGS3\launcher.exe", r"G:\Other\REDprelauncher.exe", r"C:\Temp\REDlauncher.exe"] {
            assert!(!launcher_image(path));
        }
    }

    #[test]
    fn clients_stay_with_their_own_title_and_interactive_image() {
        let game = |id: &str| Game::new("steam", id, "Game", Launch::Uri { uri: format!("steam://rungameid/{id}") });
        let mut rdr = game("1174180");
        rdr.install_dir = Some(r"G:\Missing\Red Dead Redemption 2".into());
        let mut witcher = game("292030");
        witcher.install_dir = Some(r"G:\Missing\The Witcher 3".into());
        let (rockstar, red) = (Linked::new(&rdr), Linked::new(&witcher));
        let exe = ROCKSTAR.first().unwrap();
        let launcher = RED.as_ref().unwrap();
        assert!(launcher_image(exe) && launcher_image(launcher));
        assert!(rockstar.matches(exe) && !red.matches(exe));
        assert!(red.matches(launcher) && !rockstar.matches(launcher));
        assert!(!rockstar.matches(&exe.replace("launcher.exe", "rockstarservice.exe")));
        assert!(!red.matches(&launcher.replace("redlauncher.exe", "redupdater.exe")));
        assert!(!red.matches(r"C:\Temp\REDlauncher.exe"));
    }

    #[test]
    fn shared_components_require_the_titles_own_steam_declaration_and_a_local_setup() {
        let manifest = r#""AppState" { "appid" "292030" "installdir" "The Witcher 3" "SharedDepots" { "228990" "228980" } }"#;
        assert!(uses_shared("The Witcher 3", 292030, manifest));
        assert!(!uses_shared("The Witcher 3", 19980, manifest));
        assert!(!uses_shared("Another game", 292030, manifest));
        assert!(!uses_shared("The Witcher 3", 292030, &manifest.replace("228980", "2000")));
        let linked = Linked { redist: Some("c:\\steam\\_commonredist\\".into()), ..Linked::default() };
        assert!(linked.matches(r"C:\Steam\_CommonRedist\DirectX\Jun2010\DXSETUP.exe"));
        assert!(linked.matches(r"C:\Steam\_CommonRedist\DotNet\4.8\ndp48-x86-x64-allos-enu.exe"));
        assert!(linked.matches(r"C:\Steam\_CommonRedist\vcredist\2022\VC_redist.x86.exe"));
        for path in [r"C:\Temp\DXSETUP.exe", r"C:\Steam\_CommonRedist\DirectX\..\DXSETUP.exe",
            r"C:\Steam\_CommonRedist\DotNet\4.8\ndp48-updater.exe",
            r"C:\Steam\_CommonRedist\DirectX\Jun2010\Updater.exe", r"C:\Windows\System32\msiexec.exe"] {
            assert!(!linked.matches(path));
        }
    }
}
