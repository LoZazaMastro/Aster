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

/// The uninstaller EA registered with Windows for this game, the one the EA app itself runs. It is started
/// as an administrator, so only an entry of the whole PC that points into EA's own folder is taken.
pub(crate) fn ea_uninstaller(id: &str) -> Option<PathBuf> {
    if !valid_ea_id(id) { return None; }
    let homes: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"].iter().filter_map(std::env::var_os)
        .filter_map(|root| PathBuf::from(root).join(r"Common Files\EAInstaller").canonicalize().ok()).collect();
    installed_entries().iter().filter(|entry| entry.hive == HKEY_LOCAL_MACHINE && removes_game(&entry.command))
        .filter(|entry| ea_entry(entry).is_some_and(|(offer, ..)| offer == id))
        .find_map(|entry| {
            let exe = local_path(executable(&entry.command)?)?.canonicalize().ok()?;
            (exe.is_file() && homes.iter().any(|home| exe.starts_with(home))).then(|| PathBuf::from(super::real_path(&exe.to_string_lossy())))
        })
}

fn removes_game(command: &str) -> bool {
    command.split_ascii_whitespace().any(|part| part.eq_ignore_ascii_case("uninstall_game"))
}

pub(crate) fn ea_install_state(id: &str) -> ExternalInstall {
    if !valid_ea_id(id) { return ExternalInstall::Unknown; }
    match ea_install_state_from(id, &installed_entries()) {
        // No uninstall entry: ask EA's own install check, kept from the last library sync.
        ExternalInstall::Unknown => match crate::ea_offers::install_state(id) {
            Some(true) => ExternalInstall::Complete,
            Some(false) => ExternalInstall::Incomplete,
            None => ExternalInstall::Unknown,
        },
        state => state,
    }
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
    Scan { games, ..Default::default() }
}

pub fn scan_ea() -> Scan {
    let found: Vec<Game> = installed_entries().iter().filter_map(ea_game).collect();
    let folders: HashSet<String> = found.iter().filter_map(|game| game.install_dir.as_deref()).map(str::to_ascii_lowercase).collect();
    // Games whose uninstall entry is gone but EA's install check still finds them.
    let extra = crate::ea_offers::installed_games().into_iter()
        .filter(|game| game.install_dir.as_deref().is_some_and(|dir| !folders.contains(&dir.to_ascii_lowercase())));
    deduplicate(found.into_iter().chain(extra))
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
        let exe = PathBuf::from(super::real_path(&exe.to_string_lossy()));
        let arguments = format!("--uid={}", game.source_id);
        let registry = RegKey::predef(entry.hive).open_subkey_with_flags(UNINSTALL, KEY_READ | entry.view).ok()?;
        return Some(super::Removal{marker, exe, arguments, registry, key:entry.key});
    }
    None
}

/// Titles for games the Agent records without a Windows uninstall entry (product.db carries no
/// name). Names as Blizzard's own app shows them; any other game takes its install folder's name,
/// which Battle.net sets to the title by default.
fn battle_title(uid: &str) -> Option<&'static str> {
    Some(match uid {
        "wow" => "World of Warcraft",
        "wow_classic" => "World of Warcraft Classic",
        "diablo3" => "Diablo III",
        "fenris" => "Diablo IV",
        "osi" => "Diablo II: Resurrected",
        "anbs" => "Diablo Immortal",
        "s1" => "StarCraft",
        "s2" => "StarCraft II",
        "hs_beta" => "Hearthstone",
        "heroes" => "Heroes of the Storm",
        "prometheus" => "Overwatch 2",
        "w3" => "Warcraft III: Reforged",
        "rtro" => "Blizzard Arcade Collection",
        "wlby" => "Crash Bandicoot 4: It's About Time",
        "viper" => "Call of Duty: Black Ops 4",
        "odin" => "Call of Duty: Modern Warfare",
        "zeus" => "Call of Duty: Black Ops Cold War",
        "fore" => "Call of Duty: Vanguard",
        _ => return None,
    })
}

/// Test realms and betas the Agent keeps beside the game itself. Hearthstone's real UID is `hs_beta`.
fn battle_side_build(uid: &str) -> bool {
    uid != "hs_beta" && ["_ptr", "_test", "_beta", "_alpha", "_qa"].iter().any(|suffix| uid.ends_with(suffix))
}

/// Helpers that sit next to Blizzard games and are never the game itself.
fn battle_helper(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["launcher", "crash", "error", "uninstall", "setup", "agent", "helper", "repair", "report", "redist",
        "vc_redist", "dxsetup", "battle.net", "browser", "bootstrap", "updater", "cefprocess", "handler"]
        .iter().any(|part| name.contains(part))
}

/// The game's executable in a folder product.db names: the largest program at the top or in the
/// folders Blizzard games keep it in (`_retail_`, `_classic_`, `x64`). Only for telling the running
/// game apart; it is launched through Battle.net either way.
fn battle_folder_exe(root: &Path) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    for folder in [root.to_path_buf(), root.join("_retail_"), root.join("_classic_"), root.join("_classic_era_"), root.join("x64")] {
        let Ok(items) = std::fs::read_dir(&folder) else { continue };
        for item in items.take(512).flatten() {
            let path = item.path();
            if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) || battle_helper(file_name(&path)) { continue; }
            let Ok(info) = item.metadata() else { continue };
            if !info.is_file() { continue; }
            if best.as_ref().map_or(true, |(size, _)| info.len() > *size) { best = Some((info.len(), path)); }
        }
    }
    let exe = best?.1.canonicalize().ok()?;
    exe.starts_with(root).then_some(exe)
}

/// The product code Battle.net's `--exec=launch` takes: the UID's known code, else the Agent's own
/// product code when that one is known, else the UID in capitals as for any other game.
fn battle_launch_code(uid: &str, code: &str) -> String {
    let from_uid = battle_product(uid);
    if from_uid != uid.to_ascii_uppercase() { return from_uid; }
    let from_code = battle_product(code);
    if from_code != code.to_ascii_uppercase() { from_code } else { from_uid }
}

/// A game the Agent lists as installed and playable whose uninstall entry is missing, launched the
/// same way as the others: `Battle.net.exe --exec="launch <code>"`.
fn agent_game(record: &crate::battlenet_agent::Product, client: &Path) -> Option<Game> {
    if !record.installed || !record.playable || battle_side_build(&record.uid) { return None; }
    let root = record.path.as_ref()?.canonicalize().ok()?;
    if !root.is_dir() { return None; }
    let folder = root.file_name().and_then(|name| name.to_str()).map(game_name).filter(|name| !name.is_empty());
    let name = battle_title(&record.uid).map(str::to_owned).or(folder)?;
    let launch = Launch::Exe {
        path: super::real_path(&client.to_string_lossy()),
        args: vec![format!("--exec=launch {}", battle_launch_code(&record.uid, &record.code))],
        cwd: client.parent().map(|dir| super::real_path(&dir.to_string_lossy())),
    };
    let mut game = Game::new("battlenet", &record.uid, name, launch);
    game.install_dir = Some(super::real_path(&root.to_string_lossy()));
    if let Some(exe) = battle_folder_exe(&root) { game.exe_names.extend(crate::model::exe_name(&exe.to_string_lossy())); }
    Some(game)
}

/// Registry games first; then the Agent's own records for games Windows doesn't list, skipping any
/// whose UID or folder a registry game already has.
fn with_agent_games(found: Vec<Game>, records: &[crate::battlenet_agent::Product], client: &Path) -> Vec<Game> {
    let ids: HashSet<String> = found.iter().map(|game| game.source_id.to_ascii_lowercase()).collect();
    let folders: HashSet<String> = found.iter().filter_map(|game| game.install_dir.as_deref()).map(str::to_ascii_lowercase).collect();
    let extra: Vec<Game> = records.iter()
        .filter(|record| !ids.contains(&record.uid))
        .filter_map(|record| agent_game(record, client))
        .filter(|game| game.install_dir.as_deref().is_some_and(|dir| !folders.contains(&dir.to_ascii_lowercase())))
        .collect();
    found.into_iter().chain(extra).collect()
}

pub fn scan_battlenet() -> Scan {
    let entries = installed_entries();
    let Some(client) = battlenet(&entries) else { return Scan::default() };
    let found: Vec<Game> = entries.iter().filter_map(|entry| battle_game(entry, &client)).collect();
    deduplicate(with_agent_games(found, &crate::battlenet_agent::products(), &client).into_iter())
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
    fn battlenet_adds_agent_games_missing_from_the_registry_once() {
        use crate::battlenet_agent::{parse, tests::record};
        use std::fs;
        let base = std::env::temp_dir().join(format!("aster-bnet-agent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let diablo = base.join("Diablo IV");
        let crash = base.join("Crash Bandicoot 4");
        let ptr = base.join("Overwatch Test");
        for dir in [&diablo, &crash, &ptr] { fs::create_dir_all(dir).unwrap(); }
        fs::write(diablo.join("Diablo IV.exe"), vec![0u8; 64]).unwrap();
        fs::write(diablo.join("Diablo IV Launcher.exe"), vec![0u8; 128]).unwrap();
        fs::write(diablo.join("BlizzardError.exe"), vec![0u8; 256]).unwrap();
        let build = "a3821180eceeda683cf6c7794172f390";
        let path = |dir: &Path| dir.to_string_lossy().replace('\\', "/");
        let mut db = record("fenris", "fenris", &path(&diablo), (true, true, true), build, None);
        db.extend(record("wlby", "wlby", &path(&crash), (true, true, false), build, None));
        db.extend(record("prometheus_test", "prot", &path(&ptr), (true, true, true), build, None));
        db.extend(record("wow", "wow", &path(&base.join("missing")), (true, true, true), build, None));
        db.extend(record("osi", "osi", &path(&base), (false, false, false), "", Some((0.2, 100, 80))));
        let records = parse(&db);
        let client = Path::new(r"C:\Program Files (x86)\Battle.net\Battle.net.exe");
        // Crash Bandicoot 4 is already in the registry: it stays once, as the registry has it.
        let mut registered = Game::new("battlenet", "wlby", "Crash Bandicoot 4", Launch::Uri { uri: String::new() });
        registered.install_dir = Some(super::super::real_path(&crash.canonicalize().unwrap().to_string_lossy()));
        let games = with_agent_games(vec![registered], &records, client);
        assert_eq!(games.iter().map(|game| game.source_id.as_str()).collect::<Vec<_>>(), ["wlby", "fenris"]);
        let added = &games[1];
        assert_eq!(added.name, "Diablo IV");
        // The game itself, not the larger launcher or error reporter beside it.
        assert_eq!(added.exe_names, ["diablo iv.exe"]);
        let Launch::Exe { args, .. } = &added.launch else { panic!("launched through Battle.net") };
        assert_eq!(args, &vec!["--exec=launch FENRIS".to_string()]);
        assert_eq!(battle_launch_code("prometheus", "pro"), "Pro");
        assert_eq!(battle_launch_code("newgame", "fen"), "Fen");
        assert!(battle_side_build("wow_ptr") && !battle_side_build("hs_beta"));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn only_an_ea_command_that_removes_the_game_is_run() {
        assert!(removes_game(r#""C:\Program Files (x86)\Common Files\EAInstaller\The Saboteur\Cleanup.exe" uninstall_game -autologging"#));
        assert!(!removes_game(r#""C:\Program Files (x86)\Common Files\EAInstaller\The Saboteur\Cleanup.exe" uninstall_pdlc -autologging"#));
        assert!(!removes_game(""));
        assert!(ea_uninstaller("../escape").is_none());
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
