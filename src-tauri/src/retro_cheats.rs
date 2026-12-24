//! RetroArch emulator-handled CHT entries only. Resolve the exact cartridge
//! locally against a No-Intro DAT. Only public database names enter URLs.
use super::{ppsspp, read_optional, Compatibility, Improvement, READ, RUNNING, UNAVAILABLE, WRITE};
use crate::emulators::{self, Profile};
use crate::store::AppState;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

struct System {
    folder: &'static str,
    core: &'static str,
    suffixes: &'static [&'static str],
}
fn system(id: &str) -> Option<System> {
    let (folder, core, suffixes): (_, _, &'static [&str]) = match id {
        "nes" => (
            "Nintendo - Nintendo Entertainment System",
            "FCEUmm",
            &["", " (Game Genie)"],
        ),
        "fds" => ("Nintendo - Family Computer Disk System", "FCEUmm", &[""]),
        "gb" => (
            "Nintendo - Game Boy",
            "mGBA",
            &["", " (Game Genie)", " (GameShark)"],
        ),
        "gbc" => (
            "Nintendo - Game Boy Color",
            "mGBA",
            &["", " (Game Genie)", " (GameShark)"],
        ),
        "gba" => (
            "Nintendo - Game Boy Advance",
            "mGBA",
            &["", " (Code Breaker)"],
        ),
        "snes" => (
            "Nintendo - Super Nintendo Entertainment System",
            "Snes9x",
            &["", " (Game Genie)", " (Action Replay)"],
        ),
        "n64" => ("Nintendo - Nintendo 64", "Mupen64Plus-Next", &[""]),
        "nds" => ("Nintendo - Nintendo DS", "melonDS DS", &[""]),
        "master-system" => (
            "Sega - Master System - Mark III",
            "Genesis Plus GX",
            &["", " (Action Replay)"],
        ),
        "mega-drive" => (
            "Sega - Mega Drive - Genesis",
            "Genesis Plus GX",
            &["", " (Action Replay)"],
        ),
        _ => return None,
    };
    Some(System {
        folder,
        core,
        suffixes,
    })
}

pub(super) struct Target {
    system: System,
    platform: String,
    rom: PathBuf,
    binary: PathBuf,
    root: PathBuf,
}

fn managed(profile: &Profile, platform: &str, rom: &Path, state: &AppState) -> Option<Target> {
    if profile.preset != "retroarch"
        || profile.kind != "files"
        || profile.arguments.len() != 3
        || profile.arguments[0] != "-L"
        || profile.arguments[2] != "{rom}"
    {
        return None;
    }
    let system = system(platform)?;
    let binary = PathBuf::from(&profile.executable);
    let home = emulators::managed_emulator_root(&binary, "retroarch", "retroarch.exe")?;
    let core = emulators::configured_retroarch_core(profile, platform)?;
    if !home.join("retroarch.cfg").is_file()
        || !ppsspp::safe_path(&core)
        || core.canonicalize().ok()?
            != home
                .join("cores")
                .join(crate::emulator_portable::retroarch_core_name(platform)?)
    {
        return None;
    }
    Some(Target {
        system,
        platform: platform.into(),
        rom: rom.to_owned(),
        binary,
        root: state.dir().join("emulation/retro-cheats").join(platform),
    })
}

pub(super) fn target(app: &AppHandle, id: &str) -> Option<Target> {
    let state = app.state::<AppState>();
    let user = state.user.lock().ok()?;
    let game = emulators::emulated_title(&user, id)?;
    let profiles = emulators::saved_profiles(&user.settings);
    let profile = emulators::game_profile(game, &profiles)?;
    if !crate::launch_arguments::configured_text(&user.settings, id)
        .trim()
        .is_empty()
    {
        return None;
    }
    managed(
        profile,
        emulators::game_emulation_platform(game, &user.settings)?,
        Path::new(game.rom_path.as_ref()?),
        &state,
    )
}

struct Cache {
    url: String,
    text: Arc<str>,
    expires: Instant,
}
static RECENT: Mutex<VecDeque<Cache>> = Mutex::new(VecDeque::new());

async fn fetch(segments: &[&str], limit: usize) -> Option<Arc<str>> {
    let mut url =
        reqwest::Url::parse("https://raw.githubusercontent.com/libretro/libretro-database/master")
            .ok()?;
    url.path_segments_mut().ok()?.extend(segments);
    if let Some(entry) = RECENT
        .lock()
        .ok()?
        .iter()
        .find(|row| row.url == url.as_str() && row.expires > Instant::now())
    {
        return Some(entry.text.clone());
    }
    let mut response = crate::art::client()
        .get(url.clone())
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    let mut bytes = Vec::new();
    if response.status().is_success() {
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > limit {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
    } else if response.status() != reqwest::StatusCode::NOT_FOUND {
        return None;
    }
    let text: Arc<str> = String::from_utf8_lossy(&bytes).into_owned().into();
    let mut cache = RECENT.lock().ok()?;
    cache.retain(|entry| entry.url != url.as_str());
    while cache.len() >= 64
        || cache.iter().map(|entry| entry.text.len()).sum::<usize>() + text.len() > 20 * 1024 * 1024
    {
        cache.pop_front()?;
    }
    cache.push_back(Cache {
        url: url.into(),
        text: text.clone(),
        expires: Instant::now() + Duration::from_secs(6 * 3600),
    });
    Some(text)
}

/// The largest No-Intro list read (Nintendo DS).
const DAT_LIMIT: usize = 16 * 1024 * 1024;

/// Whether No-Intro lists this console's cartridges by fingerprint.
pub(crate) fn listed(platform: &str) -> bool {
    system(platform).is_some()
}

/// A file's fingerprints with the size and date they were read at.
type Read = (u64, u64, Vec<String>);

/// The names No-Intro gives these cartridges, by the fingerprint of what is inside (as oxyROMon and Igir
/// identify a set). Only the console's public list is downloaded: nothing about the player's files leaves
/// the PC. `roms` is (path, console); the answer is by path. Fingerprints are kept in `store`, so a file
/// is read again only once it has changed.
pub(crate) async fn dump_names(
    roms: Vec<(String, &'static str)>,
    store: PathBuf,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
) -> HashMap<String, String> {
    let mut lists: HashMap<&'static str, Arc<str>> = HashMap::new();
    let mut asked = HashSet::new();
    for (_, platform) in &roms {
        let Some(system) = system(platform).filter(|_| asked.insert(*platform)) else {
            continue;
        };
        let file = format!("{}.dat", system.folder);
        if let Some(dat) = fetch(&["metadat", "no-intro", &file], DAT_LIMIT).await {
            lists.insert(*platform, dat);
        }
    }
    if lists.is_empty() {
        return HashMap::new();
    }
    tauri::async_runtime::spawn_blocking(move || {
        // Every fingerprint of a list, once: a name only where the list gives a single one.
        let known: HashMap<&'static str, HashMap<String, Option<&str>>> = lists
            .iter()
            .map(|(platform, dat)| {
                let mut names: HashMap<String, Option<&str>> = HashMap::new();
                for (digest, name) in dumps(dat) {
                    names
                        .entry(digest.to_ascii_uppercase())
                        .and_modify(|other| {
                            if *other != Some(name) {
                                *other = None;
                            }
                        })
                        .or_insert(Some(name));
                }
                (*platform, names)
            })
            .collect();
        let mut kept: HashMap<String, Read> = std::fs::read(&store)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut changed = false;
        let mut found = HashMap::new();
        for (path, platform) in roms {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let Some(names) = known.get(platform) else {
                continue;
            };
            let Some((size, date)) = std::fs::metadata(&path).ok().map(|file| {
                let date = file
                    .modified()
                    .ok()
                    .and_then(|date| date.duration_since(std::time::UNIX_EPOCH).ok());
                (file.len(), date.map_or(0, |date| date.as_secs()))
            }) else {
                continue;
            };
            if !kept
                .get(&path)
                .is_some_and(|read| read.0 == size && read.1 == date)
            {
                let hashes = crate::retro_identify::cartridge_sha1(Path::new(&path), platform)
                    .unwrap_or_default();
                kept.insert(path.clone(), (size, date, hashes));
                changed = true;
            }
            let name = kept[&path].2.iter().find_map(|hash| names.get(hash)).copied();
            if let Some(name) = name.flatten() {
                found.insert(path, name.to_owned());
            }
        }
        if changed {
            if let Ok(bytes) = serde_json::to_vec(&kept) {
                let _ = std::fs::write(&store, bytes);
            }
        }
        found
    })
    .await
    .unwrap_or_default()
}

/// The dumps of a No-Intro list: fingerprint and name.
fn dumps(dat: &str) -> impl Iterator<Item = (&str, &str)> {
    dat.lines().filter_map(|line| {
        let (file, details) = line
            .trim()
            .strip_prefix("rom ( name \"")?
            .split_once("\" ")?;
        let digest = details
            .split_once("sha1 ")?
            .1
            .split_ascii_whitespace()
            .next()?;
        let name = file.rsplit_once('.')?.0;
        (!name.is_empty()
            && name.len() <= 255
            && !name.contains(['\\', '/', '"'])
            && !name.chars().any(char::is_control))
        .then_some((digest, name))
    })
}

fn cartridge<'a>(dat: &'a str, hashes: &[String]) -> Option<&'a str> {
    for hash in hashes {
        let mut names = dumps(dat)
            .filter(|(digest, _)| digest.eq_ignore_ascii_case(hash))
            .map(|(_, name)| name);
        if let Some(name) = names.next() {
            return names.all(|item| item == name).then_some(name);
        }
    }
    None
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Code {
    name: String,
    code: String,
}
impl Code {
    fn key(&self) -> String {
        format!("retro:{:x}", Sha1::digest(self.code.as_bytes()))
    }
    fn valid(&self) -> bool {
        let name = self.name.to_ascii_lowercase();
        !name.is_empty()
            && name.len() <= 180
            && !name.contains(['"', '\\', '#', '\u{fffd}'])
            && !name.chars().any(char::is_control)
            && ![
                "bypass",
                "anti-piracy",
                "anti piracy",
                "wiimmfi",
                "wfc",
                "online",
                "piracy check",
                "master code",
                "must be on",
                "enable code",
            ]
            .iter()
            .any(|needle| name.contains(*needle))
            && (4..=240).contains(&self.code.len())
            && self
                .code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" +-:".contains(&b))
            && self.code.split('+').all(|part| !part.trim().is_empty())
    }
}

fn parse(source: &str) -> Vec<Code> {
    let mut rows = BTreeMap::<usize, HashMap<&str, &str>>::new();
    for line in source.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        let Some((index, field)) = key
            .trim()
            .strip_prefix("cheat")
            .and_then(|s| s.split_once('_'))
        else {
            continue;
        };
        let Ok(index) = index.parse::<usize>() else {
            continue;
        };
        if index >= 10000 || !matches!(field, "desc" | "code" | "handler") {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        let row = rows.entry(index).or_default();
        if row.insert(field, value).is_some() {
            row.insert("invalid", "true");
        }
    }
    rows.values()
        .filter_map(|row| {
            if row.contains_key("invalid") || row.get("handler").is_some_and(|v| *v != "0") {
                return None;
            }
            let code = Code {
                name: row.get("desc")?.trim().to_owned(),
                code: row.get("code")?.trim().to_ascii_uppercase(),
            };
            code.valid().then_some(code)
        })
        .collect()
}

struct Game {
    target: Target,
    hashes: Vec<String>,
    folder: PathBuf,
}
impl Target {
    fn identify(self) -> Option<Game> {
        let hashes = crate::retro_identify::cartridge_sha1(&self.rom, &self.platform)?;
        let folder = self.root.join(hashes.first()?);
        Some(Game {
            target: self,
            hashes,
            folder,
        })
    }
}
impl Game {
    fn selected(&self) -> Result<Vec<Code>, String> {
        let Some(raw) = read_optional(&self.folder.join("active.json"))? else {
            return Ok(vec![]);
        };
        let rows: Vec<Code> = serde_json::from_str(&raw).map_err(|_| READ)?;
        if rows.len() > 128 || !rows.iter().all(Code::valid) {
            return Err(READ.into());
        }
        Ok(rows)
    }
    async fn catalogue(&self) -> Vec<Code> {
        let system = &self.target.system;
        let dat_name = format!("{}.dat", system.folder);
        let Some(dat) = fetch(&["metadat", "no-intro", &dat_name], DAT_LIMIT).await else {
            return vec![];
        };
        let Some(name) = cartridge(&dat, &self.hashes) else {
            return vec![];
        };
        let jobs = system.suffixes.iter().copied().map(|suffix| async move {
            let file = format!("{name}{suffix}.cht");
            fetch(&["cht", system.folder, &file], 1024 * 1024)
                .await
                .map(|text| parse(&text))
                .unwrap_or_default()
        });
        futures::future::join_all(jobs)
            .await
            .into_iter()
            .flatten()
            .collect()
    }
}

pub(super) async fn rows(target: Target) -> Result<Vec<Improvement>, String> {
    let Some(game) = tauri::async_runtime::spawn_blocking(move || target.identify())
        .await
        .map_err(|_| READ)?
    else {
        return Ok(vec![]);
    };
    let own = game.selected()?;
    let extra = game.catalogue().await;
    let mut seen = HashSet::new();
    let enabled = own.len();
    Ok(own
        .into_iter()
        .chain(extra)
        .enumerate()
        .filter_map(|(i, row)| {
            if !seen.insert(row.key()) {
                return None;
            }
            Some(Improvement {
                id: row.key(),
                name: row.name,
                enabled: i < enabled,
                retro_achievements: Compatibility::Incompatible,
            })
        })
        .collect())
}

pub(super) async fn toggle(target: Target, key: String, enabled: bool) -> Result<(), String> {
    let game = tauri::async_runtime::spawn_blocking(move || target.identify())
        .await
        .map_err(|_| READ)?
        .ok_or(UNAVAILABLE)?;
    let addition = if enabled {
        Some(
            game.catalogue()
                .await
                .into_iter()
                .find(|code| code.key() == key)
                .ok_or(UNAVAILABLE)?,
        )
    } else {
        None
    };
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = super::EDIT.lock().map_err(|_| WRITE)?;
        if emulators::managed_binary_running(&game.target.binary).map_err(|_| UNAVAILABLE)? {
            return Err(RUNNING.into());
        }
        let mut rows = game.selected()?;
        rows.retain(|code| code.key() != key);
        if let Some(code) = addition {
            rows.push(code);
        }
        if rows.len() > 128 {
            return Err(WRITE.into());
        }
        let path = game.folder.join("active.json");
        let before = read_optional(&path)?;
        std::fs::create_dir_all(&game.folder).map_err(|_| WRITE)?;
        crate::emulator_bios::write_emulator_config(
            &path,
            before.as_deref(),
            &serde_json::to_string(&rows).map_err(|_| WRITE)?,
            WRITE,
        )?;
        Ok(())
    })
    .await
    .map_err(|_| WRITE.to_owned())?
}

fn cht(rows: &[Code]) -> String {
    let mut text = format!("cheats = {}\n", rows.len());
    for (i, row) in rows.iter().enumerate() {
        text.push_str(&format!("cheat{i}_desc = \"{}\"\ncheat{i}_code = \"{}\"\ncheat{i}_enable = true\ncheat{i}_handler = 0\n",row.name,row.code));
    }
    text
}

pub(crate) fn launch(
    profile: &Profile,
    platform: Option<&str>,
    rom: &Path,
    state: &AppState,
) -> Result<String, String> {
    let Some(target) = platform.and_then(|id| managed(profile, id, rom, state)) else {
        return Ok(String::new());
    };
    if !target.root.is_dir() {
        return Ok(String::new());
    }
    let Some(game) = target.identify() else {
        return Ok(String::new());
    };
    let _guard = super::EDIT.lock().map_err(|_| WRITE)?;
    let rows = game.selected()?;
    if rows.is_empty() {
        return Ok(String::new());
    }
    let root = game.folder.join("runtime");
    let core = root.join(game.target.system.core);
    if !ppsspp::safe_path(&core) {
        return Err(WRITE.into());
    }
    std::fs::create_dir_all(&core).map_err(|_| WRITE)?;
    let name = rom
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or(WRITE)?;
    let content = cht(&rows);
    // 1.22.2 also strips the final dotted portion of the already extensionless
    // content basename. Both names live in the same private per-cartridge folder.
    let mut names = vec![name];
    if let Some((legacy, _)) = name.rsplit_once('.') {
        if !legacy.is_empty() {
            names.push(legacy);
        }
    }
    for stem in names {
        let path = core.join(format!("{stem}.cht"));
        let original = read_optional(&path)?;
        crate::emulator_bios::write_emulator_config(&path, original.as_deref(), &content, WRITE)?;
    }
    let base = root
        .to_str()
        .filter(|s| !s.contains(['"', '\r', '\n', '#']))
        .ok_or(WRITE)?
        .replace('\\', "/");
    Ok(format!("cheat_database_path = \"{base}\"\ncheat_user_path = \"{base}\"\napply_cheats_after_load = \"true\"\ncheevos_hardcore_mode_enable = \"false\"\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_digest_only() {
        let line = "rom ( name \"Title (USA) (Rev 2).sfc\" size 1 sha1 010ABC )";
        assert_eq!(
            cartridge(line, &["010abc".into()]),
            Some("Title (USA) (Rev 2)")
        );
        assert_eq!(cartridge(line, &["010abd".into()]), None);
    }
    #[test]
    fn only_emulator_codes_are_accepted() {
        let rows=parse("cheat0_desc = \"Lives\"\ncheat0_code = \"1234+5678\"\ncheat0_enable = false\ncheat1_desc = Wrong\ncheat1_code = FFFF\ncheat1_handler = 1\ncheat2_desc = Notes\ncheat2_code = #include\n");
        assert_eq!(rows.len(), 1);
        assert!(cht(&rows).contains("cheat0_enable = true"));
        assert!(!cht(&rows).contains("Wrong"));
    }
}
