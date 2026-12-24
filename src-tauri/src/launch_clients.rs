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

// Rockstar's cloud and account prompts run outside Launcher.exe.
static SOCIAL_CLUB: LazyLock<Vec<String>> = LazyLock::new(|| {
    ["ProgramFiles", "ProgramFiles(x86)"].iter()
        .filter_map(|base| standard(base, r"Rockstar Games\Social Club\SocialClubHelper.exe"))
        .collect()
});

pub(super) fn social_club_image(exe: &str) -> bool {
    key(Path::new(exe)).is_some_and(|path| SOCIAL_CLUB.contains(&path))
}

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

fn ubisoft_loader(dir: &Path) -> bool {
    let bin = dir.join("bin");
    let local_bin = std::fs::symlink_metadata(&bin)
        .is_ok_and(|meta| meta.is_dir() && !crate::replaced_media::reparse_point(&meta));
    ["uplay_r1_loader.dll", "uplay_r1_loader64.dll", "uplay_r2_loader.dll", "uplay_r2_loader64.dll",
        "upc_r2_loader.dll", "upc_r2_loader64.dll"].iter()
        .any(|name| dir.join(name).is_file() || local_bin && std::fs::symlink_metadata(bin.join(name))
            .is_ok_and(|meta| meta.is_file() && !crate::replaced_media::reparse_point(&meta)))
}

pub(crate) fn uses_ubisoft(game: &Game) -> bool {
    if game.source == "ubisoft" { return true; }
    let Some(dir) = game.install_dir.as_deref().map(Path::new).filter(|dir| key(dir).is_some()) else {
        return false;
    };
    ["UbisoftConnectInstaller.exe", r"GameLauncher\UbisoftConnectInstaller.exe", r"Support\GameLauncher\UbisoftConnectInstaller.exe"]
        .iter().any(|name| dir.join(name).is_file()) || ubisoft_loader(dir)
}

fn rockstar_steam_game(id: u32) -> bool {
    matches!(id,
        12210 | 271590 | 3240220 | 1546970 | 1546990 | 1547000 // GTA IV, V and the three Definitive Editions
        | 110800 | 204100 // L.A. Noire and Max Payne 3
        | 2668510 | 1174180 | 1404210) // Red Dead Redemption, RDR2 and Red Dead Online
}

fn rockstar_bootstrap(present: impl Fn(&str) -> bool) -> Option<&'static str> {
    if present("PlayGTAV.exe") && (present("GTA5.exe") || present("GTA5_Enhanced.exe")) {
        return Some("PlayGTAV.exe");
    }
    (present("PlayRDR2.exe") && present("RDR2.exe")).then_some("PlayRDR2.exe")
}

impl Linked {
    pub(super) fn new(game: &Game) -> Self {
        let mut linked = Self::default();
        if game.is_app() || game.emulation_platform.is_some() || game.source_id.starts_with("emu-") {
            return linked;
        }
        // Game Pass resolves to the installed partner's launch record. An install
        // directory is optional for clients registered as Windows URI handlers.
        let install = game.install_dir.as_deref().map(Path::new).filter(|dir| key(dir).is_some());
        if uses_ubisoft(game) {
            let registered = reg::hklm_str(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher", "InstallDir");
            let standard = standard("ProgramFiles(x86)", r"Ubisoft\Ubisoft Game Launcher");
            for root in registered.into_iter().chain(standard) {
                linked.add_client(Path::new(&root), &["UbisoftConnect.exe", "upc.exe", "Uplay.exe", "UplayWebCore.exe"]);
            }
        }
        if game.source == "ea" || install.is_some_and(|dir|
            ["EAappInstaller_installScript.vdf", "EASteamProxy.dll", r"__Installer\EAappInstaller.exe",
                r"__Installer\Origin\redist\internal\EAappInstaller.exe"].iter().any(|name| dir.join(name).is_file())) {
            // The folder the EA app registers, wherever it was installed; the usual one when the entry is missing.
            let registered = [r"SOFTWARE\Electronic Arts\EA Desktop", r"SOFTWARE\WOW6432Node\Electronic Arts\EA Desktop"].iter()
                .find_map(|location| reg::hklm_str(location, "DesktopAppPath"))
                .and_then(|path| Path::new(&path).parent().and_then(key));
            for root in registered.into_iter().chain(standard("ProgramFiles", r"Electronic Arts\EA Desktop\EA Desktop")) {
                let names = ["EADesktop.exe", "EALauncher.exe", "EAConnect_microsoft.exe", "Link2EA.exe",
                    "EASteamLauncher.exe", "EASteamAuthHelper.exe", "EAEgsLauncher.exe"];
                let dir = Path::new(&root);
                linked.add_client(dir, &names);
                if let Ok(actual) = dir.canonicalize() { linked.add_client(&actual, &names); }
            }
        }
        if let Launch::Exe { path, .. } = &game.launch {
            if game.source == "battlenet" && crate::launcher::file_name(path).eq_ignore_ascii_case("Battle.net.exe") {
                linked.images.extend(key(Path::new(path)));
            }
        }
        let Some(dir) = install else { return linked; };
        let steam_id = match &game.launch {
            Launch::Uri { uri } => crate::launch_arguments::steam_id(game, uri)
                .filter(|&id| game.source_id.parse::<u32>() == Ok(id) && id != 0),
            _ => None,
        };
        if let Some(id) = steam_id { linked.redist = shared_folder(dir, id); }

        let bootstrap = match game.source.as_str() {
            "xbox" | "epic" => rockstar_bootstrap(|name| std::fs::symlink_metadata(dir.join(name))
                .is_ok_and(|meta| meta.is_file() && meta.len() > 0 && !crate::replaced_media::reparse_point(&meta))),
            _ => None,
        };
        if let Some(name) = bootstrap { linked.add_client(dir, &[name]); }
        if steam_id.is_some_and(rockstar_steam_game) || bootstrap.is_some()
            || dir.join(r"Redistributables\Rockstar-Games-Launcher.exe").is_file() {
            linked.images.extend(ROCKSTAR.iter().cloned());
            linked.images.extend(SOCIAL_CLUB.iter().cloned());
        }
        if matches!(steam_id, Some(292030 | 1091500)) || dir.join("REDprelauncher.exe").is_file() {
            linked.images.extend(RED.iter().cloned());
        }
        linked
    }

    fn add_client(&mut self, root: &Path, names: &[&str]) {
        self.images.extend(names.iter().filter_map(|name| key(&root.join(name))));
    }

    // Redistributables alone don't imply a second launcher.
    // Only classify the client paths this launch resolved. The label is
    // deliberately absent when more than one provider could be involved.
    pub(super) fn partner(&self) -> Option<crate::diagnostics::launch_timeline::Partner> {
        use crate::diagnostics::launch_timeline::Partner;
        let mut found = None;
        for path in &self.images {
            let client = match crate::launcher::file_name(path) {
                "ubisoftconnect.exe" | "upc.exe" | "uplay.exe" | "uplaywebcore.exe" => Partner::Ubisoft,
                "eadesktop.exe" | "ealauncher.exe" | "eaconnect_microsoft.exe" | "link2ea.exe"
                    | "easteamlauncher.exe" | "easteamauthhelper.exe" | "eaegslauncher.exe" => Partner::Ea,
                "launcher.exe" if ROCKSTAR.contains(path) => Partner::Rockstar,
                "socialclubhelper.exe" | "playrdr2.exe" | "playgtav.exe" => Partner::Rockstar,
                "redlauncher.exe" | "redprelauncher.exe" => Partner::Red,
                "battle.net.exe" => Partner::BattleNet,
                _ => continue,
            };
            if found.is_some_and(|other| other != client) { return None; }
            found = Some(client);
        }
        found
    }

    pub(super) fn has_client(&self) -> bool { !self.images.is_empty() }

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
    fn only_a_single_configured_partner_is_reported() {
        use crate::diagnostics::launch_timeline::Partner;
        let mut linked = Linked::default();
        linked.images.push("c:/unknown/launcher.exe".into());
        assert_eq!(linked.partner(), None);
        linked.images.extend(["c:/user/eadesktop.exe".into(), "c:/user/link2ea.exe".into()]);
        assert_eq!(linked.partner(), Some(Partner::Ea));
        linked.images.push("c:/user/upc.exe".into());
        assert_eq!(linked.partner(), None);
    }

    #[test]
    fn steam_partner_clients_are_known_before_launch() {
        let linked = |id: &str| {
            let mut game = Game::new("steam", id, "Test", Launch::Uri { uri: format!("steam://rungameid/{id}") });
            game.install_dir = Some(std::env::temp_dir().join(format!("aster-partner-{}-{id}", std::process::id())).to_string_lossy().into_owned());
            Linked::new(&game).has_client()
        };
        for id in ["12210", "271590", "3240220", "1546970", "1546990", "1547000", "110800", "204100",
            "2668510", "1174180", "1404210"] {
            assert!(linked(id), "{id}");
        }
        assert!(linked("1091500"));
        assert!(!linked("620"));
    }

    #[test]
    fn rockstar_link_requires_matching_steam_launch_or_both_local_images() {
        for (source, id) in [("steam", "620"), ("xbox", "12210"), ("custom", "12210")] {
            let mut game = Game::new(source, id, "Test", Launch::Uri { uri: "steam://rungameid/12210".into() });
            game.install_dir = Some(std::env::temp_dir().join(format!("aster-mismatch-{}", std::process::id())).to_string_lossy().into_owned());
            assert!(!Linked::new(&game).has_client());
        }
        for (first, second) in [("PlayGTAV.exe", "GTA5.exe"), ("PlayGTAV.exe", "GTA5_Enhanced.exe"),
            ("PlayRDR2.exe", "RDR2.exe")] {
            assert_eq!(rockstar_bootstrap(|name| name == first || name == second), Some(first));
            assert!(rockstar_bootstrap(|name| name == first).is_none());
            assert!(rockstar_bootstrap(|name| name == second).is_none());
        }
        assert!(rockstar_bootstrap(|name| matches!(name, "PlayGTAV.exe" | "RDR2.exe")).is_none());
    }

    #[test]
    fn ubisoft_loaders_may_live_next_to_the_binary() {
        let root = std::env::temp_dir().join(format!("aster-ubisoft-loader-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let unrelated = bin.join("steam_api64.dll");
        std::fs::write(&unrelated, []).unwrap();
        assert!(!ubisoft_loader(&root));
        for dir in [&root, &bin] {
            for name in ["uplay_r1_loader.dll", "uplay_r1_loader64.dll", "uplay_r2_loader64.dll", "upc_r2_loader64.dll"] {
                let path = dir.join(name);
                std::fs::write(&path, []).unwrap();
                assert!(ubisoft_loader(&root), "{name}");
                std::fs::remove_file(path).unwrap();
            }
        }
        std::fs::remove_file(unrelated).unwrap();
        std::fs::remove_dir(bin).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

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
        let helper = standard("ProgramFiles", r"Rockstar Games\Social Club\SocialClubHelper.exe").unwrap();
        assert!(social_club_image(&helper));
        assert!(!social_club_image(r"C:\Temp\SocialClubHelper.exe"));
        assert!(rockstar.matches(&helper) && !red.matches(&helper));
        assert!(!rockstar.matches(r"C:\Temp\SocialClubHelper.exe"));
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
