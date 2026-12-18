//! Stores that only exist on Windows: GOG, Xbox / Microsoft Store, Ubisoft Connect.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use super::{reg, Scan};
use crate::model::{Game, Launch};

pub(crate) fn galaxy_client() -> Option<PathBuf> {
    reg::hklm_str(r"SOFTWARE\WOW6432Node\GOG.com\GalaxyClient\paths", "client")
        .map(|dir| PathBuf::from(dir).join("GalaxyClient.exe")).filter(|p| p.is_file())
}

pub(crate) fn gog_removal(game: &Game) -> Option<super::Removal> {
    if !gog_installed(&game.source_id) { return None; }
    let games = reg::hklm(r"SOFTWARE\WOW6432Node\GOG.com\Games")?;
    let keys: Vec<_> = games.enum_keys().flatten().collect();
    for key in keys {
        let Ok(sub) = games.open_subkey(&key) else {continue};
        let id = sub.get_value::<String,_>("gameID").ok().filter(|s| !s.is_empty()).unwrap_or_else(||key.clone());
        if id != game.source_id {continue;}
        let root = PathBuf::from(sub.get_value::<String,_>("path").ok()?).canonicalize().ok()?;
        if root != Path::new(game.install_dir.as_ref()?).canonicalize().ok()? { return None; }
        let program = root.join("unins000.exe").canonicalize().ok()?;
        if program.parent() != Some(root.as_path()) || !program.is_file() { return None; }
        return Some(super::Removal{marker:program.clone(),command:std::process::Command::new(program),registry:games,key});
    }
    None
}

pub fn scan_gog() -> Scan {
    let Some(root) = reg::hklm(r"SOFTWARE\WOW6432Node\GOG.com\Games") else { return Scan::default() };
    let galaxy = galaxy_client();

    let mut games = Vec::new();
    for key in root.enum_keys().flatten() {
        let Ok(sub) = root.open_subkey(&key) else { continue };
        let get = |name: &str| sub.get_value::<String, _>(name).unwrap_or_default();
        let (name, path, id) = (get("gameName"), get("path"), get("gameID"));
        let id = if id.is_empty() { key.clone() } else { id };
        // DLC and add-ons declare the game they extend.
        if name.is_empty() || !Path::new(&path).is_dir() || !get("dependsOn").trim().is_empty() {
            continue;
        }

        let launch = match &galaxy {
            // Through Galaxy so cloud saves and the overlay keep working.
            Some(client) => Launch::Exe {
                path: client.to_string_lossy().to_string(),
                args: vec!["/command=runGame".into(), format!("/gameId={id}"), format!("/path={path}")],
                cwd: client.parent().map(|p| p.to_string_lossy().to_string()),
            },
            None => {
                let exe = get("exe");
                if exe.is_empty() {
                    continue;
                }
                let cwd = get("workingDir");
                Launch::Exe {
                    path: exe,
                    args: get("launchParam").split_whitespace().map(String::from).collect(),
                    cwd: Some(if cwd.is_empty() { path.clone() } else { cwd }),
                }
            }
        };
        let mut game = Game::new("gog", id, name, launch);
        game.exe_names.extend(crate::model::exe_name(&get("exe")));
        game.install_dir = Some(path);
        games.push(game);
    }
    Scan { games, asset_dirs: Vec::new() }
}

pub(crate) fn gog_installed(id: &str) -> bool {
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|byte| byte.is_ascii_digit()) { return false; }
    let Some(root) = reg::hklm(r"SOFTWARE\WOW6432Node\GOG.com\Games") else { return false };
    let found = root.enum_keys().flatten().take(8192).any(|key| {
        let Ok(sub) = root.open_subkey(&key) else { return false };
        let get = |field: &str| sub.get_value::<String, _>(field).unwrap_or_default();
        let registered = get("gameID");
        if if registered.is_empty() { key != id } else { registered != id } { return false; }
        if !get("dependsOn").trim().is_empty() { return false; }
        let location = PathBuf::from(get("path"));
        if !location.is_absolute() || !location.is_dir() { return false; }
        let program = get("exe");
        let exe = Path::new(program.trim().trim_matches('"'));
        if !program.is_empty() { return location.join(exe).is_file(); }
        location.join(format!("goggame-{id}.info")).is_file()
    });
    found
}

pub(crate) fn ubisoft_install_state(id: &str) -> super::ExternalInstall {
    use super::ExternalInstall;
    if !crate::playnite_catalog::valid_id("ubisoft", id) {return ExternalInstall::Unknown;}
    let Some(dir)=reg::hklm_str(&format!(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs\{id}"),"InstallDir") else {return ExternalInstall::Unknown;};
    let dir=PathBuf::from(dir.replace('/',"\\"));
    if !dir.is_absolute() || !dir.is_dir(){return ExternalInstall::Unknown;}
    if crate::client_lifecycle::ubisoft_payload(&dir) {ExternalInstall::Complete} else {ExternalInstall::Incomplete}
}

pub fn scan_ubisoft() -> Scan {
    let Some(root) = reg::hklm(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs") else { return Scan::default() };
    let mut games = Vec::new();
    for id in root.enum_keys().flatten() {
        let Ok(sub) = root.open_subkey(&id) else { continue };
        let dir: String = sub.get_value("InstallDir").unwrap_or_default();
        let dir = dir.replace('/', "\\");
        if !Path::new(&dir).is_absolute() || !crate::client_lifecycle::ubisoft_payload(Path::new(&dir)) {
            continue;
        }
        let name = reg::hklm_str(&format!(r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Uplay Install {id}"), "DisplayName")
            .filter(|n| !n.is_empty())
            .or_else(|| Path::new(dir.trim_end_matches('\\')).file_name().map(|n| n.to_string_lossy().to_string()));
        let Some(name) = name else { continue };
        let mut game = Game::new("ubisoft", id.clone(), name, Launch::Uri { uri: format!("uplay://launch/{id}/0") });
        game.install_dir = Some(dir);
        games.push(game);
    }
    Scan { games, asset_dirs: Vec::new() }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppxGame {
    family: String,
    location: String,
    app_id: Option<String>,
    display: Option<String>,
    /// Depends on a main package: an add-on, not a game.
    #[serde(default)]
    optional: bool,
}

#[derive(Deserialize)]
struct XboxDiscovery {
    packages: Vec<AppxGame>,
    starts: Vec<StartApp>,
    drives: Vec<PathBuf>,
    /// Store packages without MicrosoftGame.config: the Xbox games of the UWP generation (Forza Horizon 3,
    /// Cuphead) are among them, with every other Store app. Only an Xbox title of the account makes one a game.
    #[serde(default)]
    apps: Vec<UwpApp>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct UwpApp {
    family: String,
    location: String,
    app_id: String,
    executable: String,
}

/// The UWP packages the last Xbox scan saw, for the account's Xbox titles (accounts::merge_xbox).
static UWP_APPS: std::sync::Mutex<Vec<UwpApp>> = std::sync::Mutex::new(Vec::new());

/// Andrea, 11 Dec: Forza Horizon 3 (55 GB, installed) showed as not installed, and Install «finished» in 3 s:
/// UWP Xbox games have no MicrosoftGame.config, which the scan required. The installed game for an account
/// title `family` when its UWP package is registered and its executable is on disk.
pub(crate) fn installed_uwp_game(family: &str, name: &str) -> Option<Game> {
    let app = UWP_APPS.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .find(|app| app.family.eq_ignore_ascii_case(family)).cloned()?;
    let loc = PathBuf::from(&app.location);
    let executable = Path::new(&app.executable);
    if !relative_location(executable) || xbox_payload_missing(&loc, &[app.executable.clone()]) { return None; }
    let app_id = if app.app_id.is_empty() { "App" } else { &app.app_id };
    let mut game = Game::new("xbox", &app.family, name.to_owned(), Launch::Uri { uri: format!(r"shell:AppsFolder\{}!{app_id}", app.family) });
    game.install_dir = Some(app.location.clone());
    game.exe_names = crate::model::exe_name(&app.executable).into_iter().collect();
    Some(game)
}

#[derive(Deserialize)]
struct StartApp {
    name: String,
    aumid: String,
}

const XBOX_QUERY: &str = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$ErrorActionPreference = 'SilentlyContinue'
$packages = @(foreach ($p in Get-AppxPackage) {
  $loc = $p.InstallLocation
  if (-not $loc -or -not (Test-Path -LiteralPath (Join-Path $loc 'MicrosoftGame.config'))) { continue }
  $m = Get-AppxPackageManifest -Package $p.PackageFullName
  $app = @($m.Package.Applications.Application)[0]
  $main = [bool]$m.Package.Dependencies.MainPackageDependency
  [pscustomobject]@{ family = $p.PackageFamilyName; location = $loc; appId = [string]$app.Id; display = [string]$m.Package.Properties.DisplayName; optional = $main }
})
$apps = @(foreach ($p in Get-AppxPackage -PackageTypeFilter Main) {
  $loc = $p.InstallLocation
  if ($p.IsFramework -or "$($p.SignatureKind)" -ne 'Store' -or -not $loc) { continue }
  if (Test-Path -LiteralPath (Join-Path $loc 'MicrosoftGame.config')) { continue }
  $manifest = Join-Path $loc 'AppxManifest.xml'
  try { $x = [xml](Get-Content -LiteralPath $manifest -Raw) } catch { continue }
  $app = @($x.Package.Applications.Application)[0]
  $exe = [string]$app.Executable
  if (-not $exe -or -not $exe.EndsWith('.exe', [StringComparison]::OrdinalIgnoreCase)) { continue }
  [pscustomobject]@{ family = $p.PackageFamilyName; location = $loc; appId = [string]$app.Id; executable = $exe }
})
$starts = @(Get-StartApps | Where-Object { $_.AppID -like '*!*' } | ForEach-Object {
  [pscustomobject]@{ name = [string]$_.Name; aumid = [string]$_.AppID }
})
$drives = @([IO.DriveInfo]::GetDrives() | Where-Object { $_.DriveType -eq 'Fixed' -and $_.IsReady } | ForEach-Object { $_.RootDirectory.FullName })
ConvertTo-Json -InputObject @{ packages = $packages; starts = $starts; drives = $drives; apps = $apps } -Depth 4 -Compress
"#;

fn is_launcher(name: &str) -> bool {
    name.trim().to_lowercase().ends_with(" launcher")
}

pub fn scan_xbox() -> Scan {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", XBOX_QUERY])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(output) = output else { return Scan::default() };
    let text = String::from_utf8_lossy(&output.stdout);
    let Ok(found) = serde_json::from_str::<XboxDiscovery>(text.trim().trim_start_matches('\u{feff}')) else { return Scan::default() };

    scan_xbox_discovered(found)
}

fn scan_xbox_discovered(found: XboxDiscovery) -> Scan {
    let mut scan = Scan::default();
    *UWP_APPS.lock().unwrap_or_else(|e| e.into_inner()) = found.apps.clone();
    let mut families = HashSet::new();
    let mut starts = found.starts;
    let mut aumids = HashSet::new();
    starts.retain(|app| aumids.insert(app.aumid.to_ascii_lowercase()));
    for pkg in found.packages {
        let loc = PathBuf::from(&pkg.location);
        let visuals = read_shell_visuals(&loc.join("MicrosoftGame.config"));
        if pkg.optional || visuals.content_pack {
            continue;
        }
        let app_id = pkg.app_id.as_deref().filter(|id| !id.is_empty())
            .or_else(|| starts.iter().filter_map(|app| app.aumid.split_once('!'))
                .find(|(family, _)| family.eq_ignore_ascii_case(&pkg.family)).map(|(_, id)| id))
            .unwrap_or("Game");
        if let Some(game) = xbox_game(&loc, &visuals, &pkg.family, app_id, pkg.display.as_deref()) {
            if families.insert(pkg.family.to_ascii_lowercase()) {
                scan.asset_dirs.push(loc);
                scan.games.push(game);
            }
        }
    }

    for loc in flat_game_locations(&found.drives) {
        let visuals = read_shell_visuals(&loc.join("MicrosoftGame.config"));
        if visuals.content_pack {
            continue;
        }
        let Some(app) = registered_app(&visuals, &starts) else { continue };
        let Some((family, app_id)) = app.aumid.split_once('!') else { continue };
        if let Some(game) = xbox_game(&loc, &visuals, family, app_id, Some(&app.name)) {
            if families.insert(family.to_ascii_lowercase()) {
                scan.asset_dirs.push(loc);
                scan.games.push(game);
            }
        }
    }
    scan
}

fn xbox_game(loc: &Path, visuals: &ShellVisuals, family: &str, app_id: &str, display: Option<&str>) -> Option<Game> {
    if xbox_payload_missing(loc, &visuals.executables) {
        return None;
    }
    let name = [visuals.name.as_deref(), display].into_iter().flatten()
        .map(str::trim)
        .find(|name| !name.is_empty() && !name.starts_with("ms-resource:"))
        .map(str::to_owned)
        .or_else(|| folder_name(loc))?;
    let mut game = Game::new("xbox", family, name, Launch::Uri { uri: format!(r"shell:AppsFolder\{family}!{app_id}") });
    game.install_dir = Some(loc.to_string_lossy().into_owned());
    game.hidden = is_launcher(&game.name);
    game.exe_names = visuals.executables.iter().filter_map(|e| crate::model::exe_name(e)).collect();
    let file = |rel: &Option<String>| {
        rel.as_deref().map(Path::new).filter(|p| relative_location(p))
            .map(|p| loc.join(p)).filter(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
    };
    game.art.cover.extend(file(&visuals.square480));
    game.art.hero.extend(file(&visuals.splash));
    game.art.icon.extend(file(&visuals.square150).or_else(|| file(&visuals.store_logo)));
    Some(game)
}

fn registered_app<'a>(visuals: &ShellVisuals, starts: &'a [StartApp]) -> Option<&'a StartApp> {
    let identity = visuals.identity.as_deref()?;
    let candidates = starts.iter().filter_map(|app| {
        let (family, id) = app.aumid.split_once('!')?;
        let (name, publisher_id) = family.rsplit_once('_')?;
        (name.eq_ignore_ascii_case(identity) && publisher_id.len() == 13
            && publisher_id.bytes().all(|ch| ch.is_ascii_alphanumeric()) && !id.is_empty() && !id.contains('!'))
            .then_some((app, id))
    });
    for expected in &visuals.app_ids {
        let mut matches = candidates.clone().filter(|(_, id)| id.eq_ignore_ascii_case(expected));
        if let Some((app, _)) = matches.next().filter(|_| matches.next().is_none()) {
            return Some(app);
        }
    }
    if !visuals.app_ids.is_empty() {
        return None;
    }
    let mut candidates = candidates;
    candidates.next().filter(|_| candidates.next().is_none()).map(|(app, _)| app)
}

/// Package registration and the Start shortcut can remain after the executable is removed.
/// A protected path alone does not establish that the payload was removed.
fn xbox_payload_missing(loc: &Path, executables: &[String]) -> bool {
    let mut paths = executables.iter().map(Path::new)
        .filter(|path| relative_location(path)).peekable();
    paths.peek().is_some() && paths.all(|path| {
        match std::fs::metadata(loc.join(path)) {
            Ok(file) => !file.is_file() || file.len() == 0,
            Err(error) => matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory),
        }
    })
}

fn relative_location(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|component| matches!(component, Component::Normal(_)))
}

fn gaming_root(bytes: &[u8]) -> Option<PathBuf> {
    let payload = bytes.strip_prefix(b"RGBX\x01\x00\x00\x00")?;
    if payload.len() % 2 != 0 {
        return None;
    }
    let units: Vec<_> = payload.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    let text = String::from_utf16(units.strip_suffix(&[0])?).ok()?;
    if text.contains('\0') {
        return None;
    }
    let path = PathBuf::from(text);
    relative_location(&path).then_some(path)
}

fn flat_game_locations(drives: &[PathBuf]) -> Vec<PathBuf> {
    let mut locations = Vec::new();
    let mut roots = HashSet::new();
    for drive in drives {
        let default = drive.join("XboxGames");
        let configured = std::fs::File::open(drive.join(".GamingRoot")).ok().and_then(|file| {
            let mut bytes = Vec::new();
            file.take(4097).read_to_end(&mut bytes).ok()?;
            if bytes.len() > 4096 {
                return None;
            }
            gaming_root(&bytes).map(|root| drive.join(root))
        });
        for root in std::iter::once(default).chain(configured) {
            if !roots.insert(root.to_string_lossy().to_ascii_lowercase()) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(root) else { continue };
            for folder in entries.flatten().filter(|item| item.file_type().is_ok_and(|kind| kind.is_dir())) {
                let folder = folder.path();
                for loc in [folder.join("Content"), folder] {
                    if loc.join("MicrosoftGame.config").is_file() {
                        locations.push(loc);
                        break;
                    }
                }
            }
        }
    }
    locations
}

#[derive(Default)]
struct ShellVisuals {
    /// DLC or a content pack: the config names the game it belongs to.
    content_pack: bool,
    name: Option<String>,
    identity: Option<String>,
    app_ids: Vec<String>,
    executables: Vec<String>,
    square480: Option<String>,
    square150: Option<String>,
    store_logo: Option<String>,
    splash: Option<String>,
}

fn read_shell_visuals(path: &Path) -> ShellVisuals {
    std::fs::read_to_string(path).map(|text| parse_config(&text)).unwrap_or_default()
}

/// Elements only DLC configs have: the base game's package and Store ID, and the device the DLC
/// is built for.
const DLC_ONLY: [&str; 3] = ["MainPackageDependency", "AllowedProducts", "TargetDeviceFamilyForDLC"];

fn parse_config(text: &str) -> ShellVisuals {
    let Ok(doc) = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')) else { return ShellVisuals::default() };
    let content_pack = doc.descendants().any(|n| DLC_ONLY.contains(&n.tag_name().name()));
    let root = doc.root_element();
    if !root.has_tag_name("Game") {
        return ShellVisuals::default();
    }
    let shell = root.children().find(|node| node.has_tag_name("ShellVisuals"));
    let attr = |name: &str| shell.and_then(|node| node.attribute(name)).map(String::from);
    let identity = root.children().find(|node| node.has_tag_name("Identity"))
        .and_then(|node| node.attribute("Name")).map(String::from);
    let executable_nodes = root.descendants().filter(|node| node.has_tag_name("Executable"));
    let executables = executable_nodes.clone().filter_map(|node| node.attribute("Name").map(String::from)).collect();
    let app_ids = executable_nodes.filter_map(|node| node.attribute("Id").filter(|id| !id.is_empty()).map(String::from)).collect();
    ShellVisuals {
        content_pack,
        name: attr("DefaultDisplayName"),
        identity,
        app_ids,
        executables,
        square480: attr("Square480x480Logo"),
        square150: attr("Square150x150Logo"),
        store_logo: attr("StoreLogo"),
        splash: attr("SplashScreenImage"),
    }
}

/// `C:\XboxGames\Halo Infinite\Content` → "Halo Infinite". WindowsApps folder names are
/// package ids, so those get no fallback.
fn folder_name(loc: &Path) -> Option<String> {
    if !loc.file_name()?.eq_ignore_ascii_case("Content") {
        return None;
    }
    loc.parent()?.file_name().map(|n| n.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like Microsoft's sample DLC config for the GDK.
    const CONTENT_PACK: &str = r##"<?xml version="1.0" encoding="utf-8"?>
<Game configVersion="1">
  <Identity Name="Studio.ShooterContentPack1" Publisher="CN=Studio" Version="1.0.0.0"/>
  <ShellVisuals DefaultDisplayName="Shooter - Content Pack 1" PublisherDisplayName="Studio"
                StoreLogo="StoreLogo.png" Square150x150Logo="Logo.png" Square44x44Logo="Small.png"
                Description="Maps" BackgroundColor="#000040" SplashScreenImage="Splash.png"/>
  <StoreId>9PMD021RZT4Z</StoreId>
  <AllowedProducts>
    <AllowedProduct>9NBLGGH4PNC7</AllowedProduct>
  </AllowedProducts>
  <DesktopRegistration>
    <MainPackageDependency Name="Studio.Shooter"/>
    <ProcessorArchitecture>x64</ProcessorArchitecture>
  </DesktopRegistration>
</Game>"##;

    const GAME: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Game configVersion="1">
  <Identity Name="Studio.Shooter" Publisher="CN=Studio" Version="1.0.0.0"/>
  <ExecutableList>
    <Executable Name="shooter.exe" Id="Game"/>
  </ExecutableList>
  <ShellVisuals DefaultDisplayName="Shooter" PublisherDisplayName="Studio" Square480x480Logo="Cover.png"
                Square150x150Logo="Logo.png" StoreLogo="StoreLogo.png" SplashScreenImage="Splash.png"/>
  <StoreId>9NBLGGH4PNC7</StoreId>
  <RelatedProducts>
    <RelatedProduct>9PMD021RZT4Z</RelatedProduct>
  </RelatedProducts>
</Game>"#;

    #[test]
    fn tells_a_content_pack_from_a_game() {
        let pack = parse_config(CONTENT_PACK);
        assert!(pack.content_pack);
        assert_eq!(pack.name.as_deref(), Some("Shooter - Content Pack 1"));

        let game = parse_config(GAME);
        assert!(!game.content_pack);
        assert_eq!(game.name.as_deref(), Some("Shooter"));
        assert_eq!(game.executables, ["shooter.exe"]);
        assert_eq!(game.square480.as_deref(), Some("Cover.png"));
    }

    #[test]
    fn a_dlc_without_visuals_is_still_a_content_pack() {
        assert!(parse_config(r#"<Game configVersion="1"><TargetDeviceFamilyForDLC>PC</TargetDeviceFamilyForDLC></Game>"#).content_pack);
        assert!(!parse_config("not xml").content_pack);
    }

    #[test]
    fn gaming_root_requires_a_versioned_relative_windows_path() {
        let marker = |path: &str| {
            let mut data = b"RGBX\x01\x00\x00\x00".to_vec();
            data.extend(path.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes));
            data
        };
        assert_eq!(gaming_root(&marker("Xbox Games")), Some(PathBuf::from("Xbox Games")));
        assert_eq!(gaming_root(&marker("Giochi Xbox\\Nuovi")), Some(PathBuf::from("Giochi Xbox\\Nuovi")));
        assert_eq!(gaming_root(&marker("..\\XboxGames")), None);
        assert_eq!(gaming_root(&marker("C:\\XboxGames")), None);
        let mut unexpected = marker("XboxGames");
        unexpected[4] = 2;
        assert_eq!(gaming_root(&unexpected), None);
        assert_eq!(gaming_root(&marker("XboxGames")[..27]), None);
    }

    #[test]
    fn flat_install_matches_the_registered_application_identity() {
        let start = |aumid: &str| StartApp { name: "Shooter".into(), aumid: aumid.into() };
        let app = "studio.shooter_8wekyb3d8bbwe!Game";
        let starts = [start("Studio.Other_8wekyb3d8bbwe!Game"), start("Studio.Shooter_8wekyb3d8bbwe!Launcher"), start(app)];
        let visuals = parse_config(GAME);
        assert_eq!(registered_app(&visuals, &starts).map(|app| app.aumid.as_str()), Some(app));
        assert!(registered_app(&visuals, &starts[..2]).is_none());
        assert!(registered_app(&parse_config(CONTENT_PACK), &starts).is_none());
        assert!(registered_app(&parse_config("<App><Identity Name=\"Studio.Shooter\"/></App>"), &starts).is_none());

        let no_ids = parse_config(&GAME.replace(" Id=\"Game\"", ""));
        assert_eq!(registered_app(&no_ids, &starts[2..]).map(|app| app.aumid.as_str()), Some(app));
        assert!(registered_app(&no_ids, &starts).is_none());
    }

    #[test]
    fn tells_a_launcher_from_a_game() {
        assert!(is_launcher("Minecraft Launcher"));
        assert!(!is_launcher("Minecraft Dungeons II"));
        assert!(!is_launcher("Launcher Wars"));
    }
}
