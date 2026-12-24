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
        return Some(super::Removal{exe:PathBuf::from(super::real_path(&program.to_string_lossy())),
            // GOG's uninstaller is Inno Setup's: these make it remove the game without its own windows. Aster has
            // already asked the player.
            arguments:"/VERYSILENT /SUPPRESSMSGBOXES /NORESTART".into(),marker:program,registry:games,key});
    }
    None
}

/// A store's registry list: None when the store is not installed; the read error when the key is
/// there but cannot be opened, so its games are kept rather than dropped.
fn store_key(path: &str) -> Result<Option<winreg::RegKey>, std::io::Error> {
    match winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(path) {
        Ok(key) => Ok(Some(key)),
        Err(error) if !super::read_failed(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Every game key of a store list; a key that cannot be enumerated or opened is reported and
/// skipped, the others are read.
fn game_keys(root: &winreg::RegKey, store: &'static str, out: &mut Scan) -> Vec<(String, winreg::RegKey)> {
    let mut keys = Vec::new();
    for key in root.enum_keys() {
        match key {
            Ok(name) => match root.open_subkey(&name) {
                Ok(sub) => keys.push((name, sub)),
                Err(error) => out.skip_record(store, &format!("key {name}: {error}")),
            },
            Err(error) => out.skip_record(store, &format!("key list: {error}")),
        }
    }
    keys
}

pub fn scan_gog() -> Scan {
    let mut out = Scan::default();
    let root = match store_key(r"SOFTWARE\WOW6432Node\GOG.com\Games") {
        Ok(Some(root)) => root,
        Ok(None) => return out,
        Err(error) => { out.store_unreadable("gog", &format!("registry: {error}")); return out; }
    };
    let galaxy = galaxy_client();

    let mut games = Vec::new();
    for (key, sub) in game_keys(&root, "gog", &mut out) {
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
                    // A quoted argument can hold spaces (DOSBox: -conf "..\\some file.conf").
                    args: crate::epic_install::split_args(&get("launchParam")),
                    cwd: Some(if cwd.is_empty() { path.clone() } else { cwd }),
                }
            }
        };
        let mut game = Game::new("gog", id, name, launch);
        game.exe_names.extend(crate::model::exe_name(&get("exe")));
        game.install_dir = Some(path);
        games.push(game);
    }
    out.games = games;
    out
}

/// The folder GOG's keys give for an installed game (not an add-on).
pub(crate) fn gog_install_path(id: &str) -> Option<PathBuf> {
    if !gog_installed(id) { return None; }
    let root = reg::hklm(r"SOFTWARE\WOW6432Node\GOG.com\Games")?;
    let found = root.enum_keys().flatten().take(8192).find_map(|key| {
        let sub = root.open_subkey(&key).ok()?;
        let get = |field: &str| sub.get_value::<String, _>(field).unwrap_or_default();
        let registered = get("gameID");
        let own = if registered.is_empty() { key == id } else { registered == id };
        (own && get("dependsOn").trim().is_empty()).then(|| PathBuf::from(get("path")))
    });
    found.filter(|path| path.is_absolute() && path.is_dir())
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
    if crate::client_lifecycle::ubisoft_installed(&dir) {ExternalInstall::Complete} else {ExternalInstall::Incomplete}
}

pub fn scan_ubisoft() -> Scan {
    let mut out = Scan::default();
    let root = match store_key(r"SOFTWARE\WOW6432Node\Ubisoft\Launcher\Installs") {
        Ok(Some(root)) => root,
        Ok(None) => return out,
        Err(error) => { out.store_unreadable("ubisoft", &format!("registry: {error}")); return out; }
    };
    let mut games = Vec::new();
    for (id, sub) in game_keys(&root, "ubisoft", &mut out) {
        let dir: String = sub.get_value("InstallDir").unwrap_or_default();
        let dir = dir.replace('/', "\\");
        if !Path::new(&dir).is_absolute() || !crate::client_lifecycle::ubisoft_installed(Path::new(&dir)) {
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
    out.games = games;
    out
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
    /// The game folders under XboxGames, when the package list already walked them.
    #[serde(skip)]
    flat: Option<Vec<PathBuf>>,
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
    if crate::gamepass::stub_app(app_id) { return None; }
    let mut game = Game::new("xbox", &app.family, name.to_owned(), Launch::Uri { uri: format!(r"shell:AppsFolder\{}!{app_id}", app.family) });
    game.install_dir = Some(app.location.clone());
    game.exe_names = crate::model::exe_name(&app.executable).into_iter().collect();
    Some(game)
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
struct StartApp {
    name: String,
    aumid: String,
}

/// The package states Windows reports while a package can't be used: still being staged
/// (Gaming Services halfway through a download), on a drive that is gone or offline, or
/// waiting for a repair. Such a package is not an installed game yet, whatever its folder holds.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct PackageHealth {
    partially_staged: bool,
    not_available: bool,
    offline: bool,
    needs_remediation: bool,
}

impl PackageHealth {
    fn usable(self) -> bool {
        !(self.partially_staged || self.not_available || self.offline || self.needs_remediation)
    }
}

/// What the scan needs from one registered package. Only cheap properties are read for
/// every package; files and app list entries are read for the few that matter.
#[derive(Clone, Default, Debug)]
struct PackageFacts {
    family: String,
    /// The identity name, the part of the family before the publisher id.
    name: String,
    location: String,
    framework: bool,
    resource: bool,
    optional: bool,
    store_signed: bool,
    health: PackageHealth,
    /// The install folder holds MicrosoftGame.config: a GDK game or one of its add-ons.
    game_config: bool,
    manifest: ManifestApp,
    /// The display name Windows resolved for the package, read for games only.
    display: Option<String>,
}

impl PackageFacts {
    fn listed(&self) -> bool {
        !self.framework && !self.resource && self.health.usable() && !self.location.is_empty()
    }
}

/// The first application an AppxManifest.xml declares, and whether the package extends another.
#[derive(Clone, Default, Debug, PartialEq)]
struct ManifestApp {
    app_id: Option<String>,
    executable: Option<String>,
    display: Option<String>,
    main_dependency: bool,
}

fn parse_appx_manifest(text: &str) -> ManifestApp {
    let Ok(doc) = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')) else { return ManifestApp::default() };
    let root = doc.root_element();
    if root.tag_name().name() != "Package" {
        return ManifestApp::default();
    }
    fn child<'a, 'input>(node: roxmltree::Node<'a, 'input>, name: &str) -> Option<roxmltree::Node<'a, 'input>> {
        node.children().find(|n| n.tag_name().name() == name)
    }
    let app = child(root, "Applications").and_then(|apps| child(apps, "Application"));
    let attr = |name: &str| app.and_then(|node| node.attribute(name)).map(str::trim)
        .filter(|value| !value.is_empty()).map(String::from);
    let display = child(root, "Properties").and_then(|props| child(props, "DisplayName"))
        .and_then(|node| node.text()).map(str::trim).filter(|text| !text.is_empty()).map(String::from);
    let main_dependency = child(root, "Dependencies")
        .is_some_and(|deps| deps.children().any(|n| n.tag_name().name() == "MainPackageDependency"));
    ManifestApp { app_id: attr("Id"), executable: attr("Executable"), display, main_dependency }
}

/// Builds the same inventory the PowerShell query gave, from the packages Windows listed.
fn discovery_from(packages: &[PackageFacts], starts: Vec<StartApp>, drives: Vec<PathBuf>) -> XboxDiscovery {
    let mut games = Vec::new();
    let mut apps = Vec::new();
    for pkg in packages.iter().filter(|pkg| pkg.listed()) {
        if pkg.game_config {
            games.push(AppxGame {
                family: pkg.family.clone(),
                location: pkg.location.clone(),
                app_id: pkg.manifest.app_id.clone(),
                display: pkg.display.clone().or_else(|| pkg.manifest.display.clone()),
                optional: pkg.optional || pkg.manifest.main_dependency,
            });
            continue;
        }
        let Some(exe) = pkg.manifest.executable.as_deref() else { continue };
        if pkg.optional || !pkg.store_signed || !exe.to_ascii_lowercase().ends_with(".exe") {
            continue;
        }
        apps.push(UwpApp {
            family: pkg.family.clone(),
            location: pkg.location.clone(),
            app_id: pkg.manifest.app_id.clone().unwrap_or_default(),
            executable: exe.to_owned(),
        });
    }
    let starts = starts.into_iter().filter(|app| app.aumid.contains('!')).collect();
    XboxDiscovery { packages: games, starts, drives, apps, flat: None }
}

/// App list entries are read only for game packages and for packages whose identity matches a
/// game folder under XboxGames: those are the only places the scan looks them up.
fn wants_entries(pkg: &PackageFacts, identities: &HashSet<String>) -> bool {
    pkg.listed() && !pkg.optional && (pkg.game_config || identities.contains(&pkg.name.to_ascii_lowercase()))
}

fn fixed_drives() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|bit| mask & (1 << bit) != 0).filter_map(|bit| {
        let drive = format!("{}:\\", char::from(b'A' + bit));
        let wide: Vec<u16> = drive.encode_utf16().chain([0]).collect();
        // 3 is a fixed disk; a card reader with no card fails the metadata read.
        (unsafe { GetDriveTypeW(wide.as_ptr()) } == 3 && std::fs::metadata(&drive).is_ok()).then(|| PathBuf::from(drive))
    }).collect()
}

/// Reads the package list straight from Windows. A failure here means the API itself is
/// missing or refused, and the caller falls back to PowerShell.
fn winrt_discovery() -> windows::core::Result<XboxDiscovery> {
    use windows::core::HSTRING;
    use windows::Management::Deployment::{PackageManager, PackageTypes};

    static MTA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    MTA.get_or_init(|| unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() }.is_ok());

    let manager = PackageManager::new()?;
    let list = manager.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main | PackageTypes::Optional)?;
    let mut packages = Vec::new();
    let mut handles = Vec::new();
    for package in list {
        if let Some(facts) = package_facts(&package)? {
            packages.push(facts);
            handles.push(package);
        }
    }

    let drives = fixed_drives();
    let flat = flat_game_locations(&drives);
    let identities: HashSet<String> = flat.iter()
        .filter_map(|loc| read_shell_visuals(&loc.join("MicrosoftGame.config")).identity)
        .map(|name| name.to_ascii_lowercase()).collect();
    let mut starts = Vec::new();
    for (facts, package) in packages.iter().zip(&handles) {
        if !wants_entries(facts, &identities) { continue; }
        let Ok(entries) = package.GetAppListEntries() else { continue };
        for entry in &entries {
            let Ok(aumid) = entry.AppUserModelId() else { continue };
            let name = entry.DisplayInfo().and_then(|info| info.DisplayName()).map(|n| n.to_string()).unwrap_or_default();
            starts.push(StartApp { name, aumid: aumid.to_string() });
        }
    }
    let mut found = discovery_from(&packages, starts, drives);
    found.flat = Some(flat);
    Ok(found)
}

fn package_facts(package: &windows::ApplicationModel::Package) -> windows::core::Result<Option<PackageFacts>> {
    use windows::ApplicationModel::PackageSignatureKind;
    if package.IsFramework()? || package.IsResourcePackage().unwrap_or(false) {
        return Ok(None);
    }
    let status = package.Status()?;
    let health = PackageHealth {
        partially_staged: status.IsPartiallyStaged().unwrap_or(false),
        not_available: status.NotAvailable()?,
        offline: status.PackageOffline()?,
        needs_remediation: status.NeedsRemediation()?,
    };
    let id = package.Id()?;
    let mut facts = PackageFacts { family: id.FamilyName()?.to_string(), name: id.Name()?.to_string(), health, ..Default::default() };
    if !health.usable() {
        return Ok(Some(facts));
    }
    facts.location = match package.InstalledPath() {
        Ok(path) => path.to_string(),
        // Windows older than 2004 has no InstalledPath: let PowerShell do the whole scan.
        Err(error) if error.code() == windows::Win32::Foundation::E_NOINTERFACE => return Err(error),
        Err(_) => String::new(),
    };
    if facts.location.is_empty() {
        return Ok(Some(facts));
    }
    facts.optional = package.IsOptional().unwrap_or(false);
    facts.store_signed = package.SignatureKind().is_ok_and(|kind| kind == PackageSignatureKind::Store);
    let loc = Path::new(&facts.location);
    facts.game_config = loc.join("MicrosoftGame.config").is_file();
    if facts.game_config || (facts.store_signed && !facts.optional) {
        facts.manifest = std::fs::read_to_string(loc.join("AppxManifest.xml")).map(|text| parse_appx_manifest(&text)).unwrap_or_default();
    }
    if facts.game_config {
        facts.display = package.DisplayName().ok().map(|name| name.to_string()).filter(|name| !name.trim().is_empty());
    }
    Ok(Some(facts))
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
    let found = match winrt_discovery() {
        Ok(found) => found,
        Err(error) => {
            crate::failure::warn(crate::failure::Code::XboxInventoryFallback,
                &format!("package list unavailable ({:#010x}), reading it through PowerShell", error.code().0));
            let Some(found) = powershell_discovery() else {
                // Neither inventory answered: that says nothing about what is installed.
                let mut out = Scan::default();
                out.store_unreadable("xbox", "no package list from Windows");
                return out;
            };
            found
        }
    };
    scan_xbox_discovered(found)
}

fn powershell_discovery() -> Option<XboxDiscovery> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", XBOX_QUERY])
        .creation_flags(CREATE_NO_WINDOW)
        .output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str::<XboxDiscovery>(text.trim().trim_start_matches('\u{feff}')).ok()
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

    let flat = found.flat.unwrap_or_else(|| flat_game_locations(&found.drives));
    for loc in flat {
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
    if crate::gamepass::stub_app(app_id) || (!visuals.app_ids.is_empty() && visuals.app_ids.iter().all(|id| crate::gamepass::stub_app(id)))
        || xbox_payload_missing(loc, &visuals.executables) {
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

    #[test]
    fn a_store_that_is_not_installed_is_not_an_unreadable_store() {
        assert!(matches!(store_key(r"SOFTWARE\Aster test\No such store"), Ok(None)));
        // A key that cannot be opened is reported and skipped; the list goes on.
        let mut out = Scan::default();
        out.skip_record("gog", "key 1207658924: access denied");
        out.skip_record("gog", "key 1207658925: access denied");
        assert_eq!(out.partial, ["gog"]);
        assert!(out.unreadable.is_empty());
    }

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

    const APPX_GAME: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10">
  <Identity Name="Studio.Shooter" Publisher="CN=Studio" Version="1.0.0.0"/>
  <Properties><DisplayName>ms-resource:AppName</DisplayName></Properties>
  <Applications>
    <Application Id="Game" Executable="shooter.exe" EntryPoint="Windows.FullTrustApplication"/>
    <Application Id="Tool" Executable="tool.exe"/>
  </Applications>
</Package>"#;

    const APPX_DLC: &str = r#"<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap3="http://schemas.microsoft.com/appx/manifest/uap/windows10/3">
  <Properties><DisplayName>Shooter - Maps</DisplayName></Properties>
  <Dependencies><uap3:MainPackageDependency Name="Studio.Shooter"/></Dependencies>
</Package>"#;

    fn package(name: &str) -> PackageFacts {
        PackageFacts {
            family: format!("{name}_8wekyb3d8bbwe"),
            name: name.into(),
            location: format!(r"C:\XboxGames\{name}\Content"),
            store_signed: true,
            ..Default::default()
        }
    }

    #[test]
    fn reads_the_first_application_and_the_main_package_dependency() {
        let game = parse_appx_manifest(APPX_GAME);
        assert_eq!(game.app_id.as_deref(), Some("Game"));
        assert_eq!(game.executable.as_deref(), Some("shooter.exe"));
        assert_eq!(game.display.as_deref(), Some("ms-resource:AppName"));
        assert!(!game.main_dependency);

        let dlc = parse_appx_manifest(APPX_DLC);
        assert!(dlc.main_dependency && dlc.app_id.is_none());
        assert_eq!(dlc.display.as_deref(), Some("Shooter - Maps"));
        assert_eq!(parse_appx_manifest("<Game/>"), ManifestApp::default());
        assert_eq!(parse_appx_manifest("not xml"), ManifestApp::default());
    }

    #[test]
    fn a_package_windows_cannot_use_is_not_installed() {
        assert!(PackageHealth::default().usable());
        for broken in [
            PackageHealth { partially_staged: true, ..Default::default() },
            PackageHealth { not_available: true, ..Default::default() },
            PackageHealth { offline: true, ..Default::default() },
            PackageHealth { needs_remediation: true, ..Default::default() },
        ] {
            assert!(!broken.usable(), "{broken:?}");
            let pkg = PackageFacts { health: broken, game_config: true, manifest: parse_appx_manifest(APPX_GAME), ..package("Studio.Shooter") };
            let found = discovery_from(&[pkg.clone()], Vec::new(), Vec::new());
            assert!(found.packages.is_empty() && found.apps.is_empty());
            assert!(!wants_entries(&pkg, &HashSet::from(["studio.shooter".to_owned()])));
        }
    }

    #[test]
    fn maps_packages_like_the_powershell_query() {
        let game = PackageFacts { game_config: true, manifest: parse_appx_manifest(APPX_GAME), display: Some("Shooter".into()), ..package("Studio.Shooter") };
        let dlc = PackageFacts { game_config: true, manifest: parse_appx_manifest(APPX_DLC), ..package("Studio.ShooterMaps") };
        let optional = PackageFacts { game_config: true, optional: true, ..package("Studio.ShooterPack") };
        let uwp = PackageFacts { manifest: ManifestApp { app_id: Some("App".into()), executable: Some("Forza.EXE".into()), ..Default::default() }, ..package("Studio.Forza") };
        let sideloaded = PackageFacts { store_signed: false, ..uwp.clone() };
        let script_app = PackageFacts { manifest: ManifestApp { executable: Some("app.js".into()), ..Default::default() }, ..package("Studio.Web") };
        let framework = PackageFacts { framework: true, game_config: true, ..package("Microsoft.VCLibs") };
        let resource = PackageFacts { resource: true, game_config: true, ..package("Studio.Shooter.it") };
        let no_location = PackageFacts { location: String::new(), game_config: true, ..package("Studio.Gone") };
        let starts = vec![
            StartApp { name: "Shooter".into(), aumid: "Studio.Shooter_8wekyb3d8bbwe!Game".into() },
            StartApp { name: "Not a package app".into(), aumid: "Microsoft.Windows.Explorer".into() },
        ];
        let found = discovery_from(&[game, dlc, optional, uwp, sideloaded, script_app, framework, resource, no_location], starts, vec![PathBuf::from(r"D:\")]);

        let games: Vec<_> = found.packages.iter().map(|p| (p.family.as_str(), p.app_id.as_deref(), p.display.as_deref(), p.optional)).collect();
        assert_eq!(games, [
            ("Studio.Shooter_8wekyb3d8bbwe", Some("Game"), Some("Shooter"), false),
            ("Studio.ShooterMaps_8wekyb3d8bbwe", None, Some("Shooter - Maps"), true),
            ("Studio.ShooterPack_8wekyb3d8bbwe", None, None, true),
        ]);
        let apps: Vec<_> = found.apps.iter().map(|a| (a.family.as_str(), a.app_id.as_str(), a.executable.as_str())).collect();
        assert_eq!(apps, [("Studio.Forza_8wekyb3d8bbwe", "App", "Forza.EXE")]);
        assert_eq!(found.starts.len(), 1);
        assert_eq!(found.drives, [PathBuf::from(r"D:\")]);
    }

    #[test]
    fn app_entries_are_read_only_where_the_scan_uses_them() {
        let flat = HashSet::from(["studio.flat".to_owned()]);
        assert!(wants_entries(&PackageFacts { game_config: true, ..package("Studio.Shooter") }, &flat));
        assert!(wants_entries(&package("Studio.Flat"), &flat));
        assert!(!wants_entries(&package("Studio.Notes"), &flat));
        assert!(!wants_entries(&PackageFacts { optional: true, game_config: true, ..package("Studio.Pack") }, &flat));
    }

    #[test]
    fn a_staged_game_keeps_its_id_once_it_is_ready() {
        let dir = std::env::temp_dir().join(format!("aster-xbox-scan-{}", std::process::id()));
        let content = dir.join("Shooter").join("Content");
        std::fs::create_dir_all(&content).unwrap();
        std::fs::write(content.join("MicrosoftGame.config"), GAME).unwrap();
        std::fs::write(content.join("shooter.exe"), b"MZ").unwrap();
        let ready = PackageFacts {
            location: content.to_string_lossy().into_owned(),
            game_config: true,
            manifest: parse_appx_manifest(APPX_GAME),
            ..package("Studio.Shooter")
        };
        let staged = PackageFacts { health: PackageHealth { partially_staged: true, ..Default::default() }, ..ready.clone() };
        let flat = |found: XboxDiscovery| XboxDiscovery { flat: Some(Vec::new()), ..found };

        assert!(scan_xbox_discovered(flat(discovery_from(&[staged], Vec::new(), Vec::new()))).games.is_empty());
        let scan = scan_xbox_discovered(flat(discovery_from(&[ready], Vec::new(), Vec::new())));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(scan.games.len(), 1);
        let game = &scan.games[0];
        assert_eq!((game.id.as_str(), game.name.as_str()), ("xbox:Studio.Shooter_8wekyb3d8bbwe", "Shooter"));
        assert!(matches!(&game.launch, Launch::Uri { uri } if uri == r"shell:AppsFolder\Studio.Shooter_8wekyb3d8bbwe!Game"));
    }

    #[test]
    fn tells_a_launcher_from_a_game() {
        assert!(is_launcher("Minecraft Launcher"));
        assert!(!is_launcher("Minecraft Dungeons II"));
        assert!(!is_launcher("Launcher Wars"));
    }
}
