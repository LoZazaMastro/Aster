//! Read-only discovery of games installed by the EA app and Battle.net clients.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf, Prefix};

use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
use winreg::RegKey;

use super::{ExternalInstall, Scan};
use crate::model::{Game, Launch};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const MAX_INSTALLERS: usize = 4096;
const MAX_XML_SIZE: u64 = 512 * 1024;

struct InstallEntry {
    hive: winreg::HKEY,
    view: u32,
    key: String,
    name: String,
    publisher: String,
    location: String,
    icon: String,
    command: String,
}

fn installed_entries() -> Vec<InstallEntry> {
    let mut entries = Vec::new();
    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(root) = RegKey::predef(hive).open_subkey_with_flags(UNINSTALL, KEY_READ | view) else { continue };
            for subkey in root.enum_keys().take(MAX_INSTALLERS).flatten() {
                let Ok(item) = root.open_subkey_with_flags(&subkey, KEY_READ | view) else { continue };
                let get = |key: &str| item.get_value::<String, _>(key).unwrap_or_default();
                let location = get("InstallLocation");
                let name = get("DisplayName");
                if location.is_empty() || name.is_empty() || location.len() > 4096 || name.len() > 400 { continue; }
                entries.push(InstallEntry { hive, view, key: subkey,
                    name, location, publisher: get("Publisher"), icon: get("DisplayIcon"), command: get("UninstallString"),
                });
            }
        }
    }
    entries
}

fn local_path(value: &str) -> Option<PathBuf> {
    let path = PathBuf::from(value.trim().trim_matches('"'));
    match path.components().next() {
        Some(Component::Prefix(prefix)) if path.is_absolute() && matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) => Some(path),
        _ => None,
    }
}

fn executable(text: &str) -> Option<&str> {
    let text = text.trim();
    if let Some(quoted) = text.strip_prefix('"') {
        return quoted.split_once('"').map(|(path, _)| path);
    }
    let suffix = text.to_ascii_lowercase().find(".exe")? + 4;
    let tail = text.get(suffix..)?;
    if !tail.starts_with(|ch: char| ch == ',' || ch.is_whitespace()) && !tail.is_empty() { return None; }
    text.get(..suffix)
}

fn local_exe(root: &Path, text: &str) -> Option<PathBuf> {
    let path = local_path(text)?.canonicalize().ok()?;
    (path.starts_with(root) && path.is_file() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe"))).then_some(path)
}

fn file_name(path: &Path) -> &str {
    path.file_name().and_then(|name| name.to_str()).unwrap_or_default()
}

fn game_name(text: &str) -> String {
    text.trim().replace(['™', '®'], "")
}

fn store_game(source: &str, id: &str, entry: &InstallEntry, root: &Path, exe: &Path, launch: Launch) -> Game {
    let mut game = Game::new(source, id, game_name(&entry.name), launch);
    game.install_dir = Some(super::real_path(&root.to_string_lossy()));
    game.exe_names.extend(crate::model::exe_name(&exe.to_string_lossy()));
    game
}

fn valid_ea_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 96
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

/// EA writes the launch offer ID and relative executable candidates into its per-game installer
/// manifest. Bracketed registry references use the verified installation folder from Windows.
fn ea_manifest(text: &str) -> Option<(String, Vec<String>)> {
    let doc = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).ok()?;
    let root = doc.root_element();
    let ids = root.children().find(|n| n.has_tag_name("contentIDs"))?;
    let id = ids.children().filter(|n| n.has_tag_name("contentID"))
        .filter_map(|n| n.text()).map(str::trim).find(|id| valid_ea_id(id))?;
    // A launcher marked as a trial or hidden is not the game's own executable.
    let flagged = |launcher: roxmltree::Node, name: &str| launcher.children().any(|child| child.has_tag_name(name)
        && child.text().is_some_and(|value| value.trim().eq_ignore_ascii_case("true")));
    let candidates = root.descendants().filter(|n| n.has_tag_name("filePath") && n.parent().is_some_and(|p| p.has_tag_name("launcher")
            && !flagged(p, "trial") && !flagged(p, "hidden")))
        .filter_map(|n| n.text()).map(str::trim)
        .filter_map(|path| if path.starts_with('[') { path.split_once(']').map(|(_, p)| p) } else { Some(path) })
        .filter(|path| !path.to_ascii_lowercase().contains("trial")).take(12).map(str::to_owned).collect();
    Some((id.to_owned(), candidates))
}

fn ea_entry(entry: &InstallEntry) -> Option<(String, PathBuf, Vec<String>)> {
    let vendor = entry.publisher.to_ascii_lowercase();
    if !vendor.starts_with("electronic arts") && vendor != "ea" { return None; }
    let cleanup = executable(&entry.command)?.to_ascii_lowercase().replace('/', "\\");
    if !cleanup.ends_with("\\cleanup.exe") || !cleanup.contains("\\eainstaller\\") { return None; }
    let root = local_path(&entry.location)?.canonicalize().ok()?;
    let manifest = root.join("__Installer").join("installerdata.xml").canonicalize().ok()?;
    if !manifest.starts_with(&root) || !manifest.is_file() { return None; }
    let mut text = String::new();
    File::open(manifest).ok()?.take(MAX_XML_SIZE + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 > MAX_XML_SIZE { return None; }
    let (id, candidates) = ea_manifest(&text)?;
    Some((id, root, candidates))
}

fn ea_executable(entry: &InstallEntry, root: &Path, candidates: &[String]) -> Option<PathBuf> {
    executable(&entry.icon).and_then(|path| local_exe(root, path)).or_else(|| {
        candidates.iter().filter_map(|value| {
            let path = Path::new(value);
            if !path.components().all(|component| matches!(component, Component::Normal(_) | Component::CurDir)) { return None; }
            local_exe(root, &root.join(path).to_string_lossy())
        }).next()
    })
}

pub(crate) fn ea_install_state(id: &str) -> ExternalInstall {
    if !valid_ea_id(id) { return ExternalInstall::Unknown; }
    ea_install_state_from(id, &installed_entries())
}

fn ea_install_state_from(id: &str, entries: &[InstallEntry]) -> ExternalInstall {
    let mut partial = false;
    for entry in entries {
        let Some((offer, root, candidates)) = ea_entry(entry) else { continue; };
        if offer != id { continue; }
        if ea_executable(entry, &root, &candidates).is_some() { return ExternalInstall::Complete; }
        partial = true;
    }
    if partial { ExternalInstall::Incomplete } else { ExternalInstall::Unknown }
}

fn ea_game(entry: &InstallEntry) -> Option<Game> {
    let (id, root, candidates) = ea_entry(entry)?;
    let exe = ea_executable(entry, &root, &candidates)?;
    let launch_id = id.replace(':', "%3A");
    let launch = Launch::Uri { uri: format!("origin2://game/launch/?offerIds={launch_id}") };
    Some(store_game("ea", &id, entry, &root, &exe, launch))
}

fn battle_uid(command: &str) -> Option<String> {
    let exe = executable(command)?.to_ascii_lowercase().replace('/', "\\");
    if !exe.ends_with("\\battle.net\\agent\\blizzard uninstaller.exe") { return None; }
    let text = command.trim();
    let tail = if let Some(quoted) = text.strip_prefix('"') {
        quoted.split_once('"')?.1
    } else {
        text.get(exe.len()..)?
    };
    let raw = tail.split_ascii_whitespace().find_map(|arg| {
        let arg = arg.trim_matches('"');
        let (option, value) = arg.split_once('=')?;
        option.eq_ignore_ascii_case("--uid").then_some(value.trim_matches('"'))
    })?;
    (!raw.is_empty() && raw.len() <= 48 && raw.as_bytes()[0].is_ascii_alphanumeric()
        && raw.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
        .then(|| raw.to_ascii_lowercase())
}

fn battle_product(uid: &str) -> String {
    // Registry install UIDs and Battle.net launch product codes differ on these older games.
    match uid {
        "diablo3" => "D3".into(),
        "hs_beta" => "WTCG".into(),
        "heroes" => "Hero".into(),
        "prometheus" => "Pro".into(),
        "viper" => "VIPR".into(),
        "lazarus" => "LAZR".into(),
        "gryphon" => "GRY".into(),
        "scorpio" => "SCOR".into(),
        "arkansas" => "ARK".into(),
        "libra" => "LBRA".into(),
        "pinta" => "PNTA".into(),
        "wow" => "WoW".into(),
        "wow_classic" => "WoWC".into(),
        "wow_classic_era" => "WoWE".into(),
        "fen" => "Fen".into(),
        _ => uid.to_ascii_uppercase(),
    }
}

fn battlenet(entries: &[InstallEntry]) -> Option<PathBuf> {
    entries.iter().find_map(|entry| {
        if battle_uid(&entry.command).as_deref() != Some("battle.net") { return None; }
        let root = local_path(&entry.location)?.canonicalize().ok()?;
        local_exe(&root, &root.join("Battle.net.exe").to_string_lossy())
    })
}

fn battle_game(entry: &InstallEntry, client: &Path) -> Option<Game> {
    let id = battle_uid(&entry.command)?;
    let name = entry.name.to_ascii_lowercase();
    if matches!(id.as_str(), "battle.net" | "agent" | "bna") || name.ends_with(" test")
        || name.ends_with(" beta") || name.contains("public test realm") || id.ends_with("_ptr") {
        return None;
    }
    let root = local_path(&entry.location)?.canonicalize().ok()?;
    let exe = local_exe(&root, executable(&entry.icon)?)?;
    if file_name(&exe).eq_ignore_ascii_case("battle.net.exe") || file_name(&exe).eq_ignore_ascii_case("battle.net launcher.exe") { return None; }
    let launch = Launch::Exe {
        path: super::real_path(&client.to_string_lossy()),
        args: vec![format!("--exec=launch {}", battle_product(&id))],
        cwd: client.parent().map(|dir| super::real_path(&dir.to_string_lossy())),
    };
    Some(store_game("battlenet", &id, entry, &root, &exe, launch))
}

fn deduplicate(games: impl Iterator<Item = Game>) -> Scan {
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    let games = games.filter(|game| {
        ids.insert(game.id.to_ascii_lowercase())
            && paths.insert((game.install_dir.as_deref().unwrap_or_default().to_ascii_lowercase(), game.exe_names.clone()))
    }).collect();
    Scan { games, asset_dirs: Vec::new() }
}

pub fn scan_ea() -> Scan {
    deduplicate(installed_entries().iter().filter_map(ea_game))
}

pub(crate) fn battle_client() -> Option<PathBuf> { battlenet(&installed_entries()) }

pub(crate) fn battle_removal(game: &Game) -> Option<super::Removal> {
    let entries = installed_entries();
    let client = battlenet(&entries)?;
    for entry in entries {
        if battle_uid(&entry.command).as_deref() != Some(&game.source_id) { continue; }
        let installed = battle_game(&entry, &client)?;
        if installed.id != game.id { continue; }
        let root = local_path(&entry.location)?.canonicalize().ok()?;
        let marker = local_exe(&root, executable(&entry.icon)?)?;
        let exe = local_path(executable(&entry.command)?)?.canonicalize().ok()?;
        let official = PathBuf::from(std::env::var_os("ProgramData")?).join(r"Battle.net\Agent\Blizzard Uninstaller.exe").canonicalize().ok()?;
        if exe != official || !exe.is_file() {return None;}
        let mut command = std::process::Command::new(exe);
        command.arg(format!("--uid={}",game.source_id));
        let registry = RegKey::predef(entry.hive).open_subkey_with_flags(UNINSTALL, KEY_READ | entry.view).ok()?;
        return Some(super::Removal{marker, command, registry, key:entry.key});
    }
    None
}

pub fn scan_battlenet() -> Scan {
    let entries = installed_entries();
    let Some(client) = battlenet(&entries) else { return Scan::default() };
    deduplicate(entries.iter().filter_map(|entry| battle_game(entry, &client)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ea_watcher_reads_a_real_manifest_and_executable_before_emitting_done() {
        use std::fs;
        use crate::client_lifecycle::{install_event,removed};
        let folder=std::env::temp_dir().join(format!("aster-ea-watch-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&folder).unwrap();
        let entry=InstallEntry{hive:HKEY_CURRENT_USER,view:KEY_WOW64_32KEY,key:"Fixture".into(),name:"Fixture".into(),publisher:"Electronic Arts".into(),location:folder.to_string_lossy().into_owned(),
            command:r"C:\EAInstaller\Cleanup.exe".into(),icon:String::new()};
        let state=|| ea_install_state_from("OFB-EAST:22", std::slice::from_ref(&entry));
        assert_eq!(install_event(state(),false,true),"client");
        let installer=folder.join("__Installer");fs::create_dir(&installer).unwrap();
        let manifest=installer.join("installerdata.xml");
        fs::write(&manifest,r#"<game><contentIDs><contentID>OFB-EAST:22</contentID></contentIDs><launcher><filePath>Game.exe</filePath></launcher></game>"#).unwrap();
        assert_eq!(install_event(state(),false,true),"installing");
        let unrelated = ea_install_state_from("OFB-EAST:23", std::slice::from_ref(&entry));
        assert_eq!(install_event(unrelated,false,true),"client");
        let exe=folder.join("Game.exe");fs::write(&exe,b"test payload").unwrap();
        assert_eq!(install_event(state(),false,true),"done");
        assert!(!removed(true,&manifest,false,ea_game(&entry).is_some()));
        fs::remove_file(&exe).unwrap();
        assert!(!removed(true,&manifest,false,ea_game(&entry).is_some()));
        fs::remove_file(&manifest).unwrap();
        assert!(removed(true,&manifest,false,ea_game(&entry).is_some()));
        fs::remove_dir(installer).unwrap();fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn ea_accepts_real_content_ids_and_limits_launch_candidates_to_game_entries() {
        let xml = r#"<?xml version="1.0"?>
            <game><contentIDs><contentID>a&amp;b</contentID><contentID>197044</contentID></contentIDs>
            <launcher><filePath>[HKEY_LOCAL_MACHINE\EA\Install Dir]game_trial.exe</filePath></launcher>
            <launcher><filePath>[HKEY_LOCAL_MACHINE\EA\Install Dir]Binaries\game.exe</filePath></launcher>
            <installer><filePath>cleanup.exe</filePath></installer></game>"#;
        assert_eq!(ea_manifest(xml), Some(("197044".into(), vec![r"Binaries\game.exe".into()])));
        let flagged = r#"<game><contentIDs><contentID>197044</contentID></contentIDs>
            <launcher><filePath>Demo.exe</filePath><trial>true</trial></launcher>
            <launcher><filePath>Tool.exe</filePath><hidden>true</hidden></launcher>
            <launcher><filePath>Game.exe</filePath><trial>false</trial><hidden>false</hidden></launcher></game>"#;
        assert_eq!(ea_manifest(flagged), Some(("197044".into(), vec!["Game.exe".into()])));
        assert!(ea_manifest("<game><contentIDs><contentID>path/escape</contentID></contentIDs></game>").is_none());
        assert!(ea_manifest("<!DOCTYPE game [<!ENTITY a SYSTEM 'file:///private'>]><game>&a;</game>").is_none());
    }

    #[test]
    fn battlenet_resolves_game_uid_instead_of_using_uninstall_args_for_launch() {
        let uninstall = r#""C:\ProgramData\Battle.net\Agent\Blizzard Uninstaller.exe" --lang=itIT --uid="wlby" --displayname="Crash Bandicoot 4""#;
        assert_eq!(battle_uid(uninstall).as_deref(), Some("wlby"));
        assert_eq!(battle_product("wlby"), "WLBY");
        assert_eq!(battle_product("hs_beta"), "WTCG");
        assert_eq!(battle_product("diablo3"), "D3");
        assert_eq!(battle_uid(r"C:\Other\uninstall.exe --uid=wlby"), None);
        assert_eq!(battle_uid(r"C:\Battle.net\Agent\Blizzard Uninstaller.exe --uid=foo/bar"), None);
        assert_eq!(executable(r#""C:\Games\Example.exe",0"#), Some(r"C:\Games\Example.exe"));
        assert!(local_path(r"\\server\share\game.exe").is_none());
    }
}
