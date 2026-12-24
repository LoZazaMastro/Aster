//! Embedded, pinned firmware groups. Only a complete group may enter the folder importer.
use super::fetch;
use crate::emulators::rom_discovery::plain_path;
use futures::{stream, StreamExt, TryStreamExt};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

#[path = "scummvm.rs"]
pub(crate) mod scummvm;

const INVALID: &str = "Firmware source is not pinned";
const CACHE: &str = "Could not verify the firmware cache";
const PARALLEL: usize = 3;
static RESOLVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CATALOG: LazyLock<Option<Catalog>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../retrobios-downloads.json")).ok());

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    commit: String,
    groups: Vec<Group>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Group {
    pub(crate) preset: String,
    pub(crate) requirement: String,
    files: Vec<Entry>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    source: String,
    size: u64,
    sha256: String,
    asset: Option<String>,
}

fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn filename(name: &str) -> bool {
    if !super::basename(name) || name.ends_with('.') {
        return false;
    }
    let stem = name.split('.').next().unwrap_or_default().to_ascii_lowercase();
    !matches!(stem.as_str(), "aux" | "con" | "prn" | "nul")
        && !(stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn source_url(commit: &str, file: &Entry) -> Option<Url> {
    if !hex(commit, 40)
        || !file.source.starts_with("bios/")
        || !filename(&file.name)
        || !(1..=(300 << 20)).contains(&file.size)
        || !hex(&file.sha256, 64)
    {
        return None;
    }
    for part in file.source.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains(['\\', ':', '?', '#', '%'])
            || part.chars().any(char::is_control)
        {
            return None;
        }
    }
    let source = file.source.to_ascii_lowercase();
    let xbox = source.starts_with("bios/microsoft/xbox/");
    if source.contains("keys")
        || source.contains("key.txt")
        || (!xbox && (source.contains("hdd") || source.contains(".qcow")))
        || source.contains(".iso")
    {
        return None;
    }
    if let Some(asset) = file.asset.as_deref() {
        if !filename(asset)
            || file.source.rsplit('/').next() != Some(asset)
            || !file.name.to_ascii_lowercase().ends_with(".pup")
        {
            return None;
        }
        let mut url =
            Url::parse("https://github.com/Abdess/retrobios/releases/download/large-files").ok()?;
        url.path_segments_mut().ok()?.push(asset);
        Some(url)
    } else {
        let mut url = Url::parse("https://raw.githubusercontent.com/Abdess/retrobios").ok()?;
        url.path_segments_mut()
            .ok()?
            .push(commit)
            .extend(file.source.split('/'));
        Some(url)
    }
}

fn xbox_member(group: &Group, file: &Entry) -> bool {
    if file.asset.is_some() || !filename(&file.name) { return false; }
    let dir = match (group.requirement.as_str(), file.name.as_str()) {
        ("xemu-standard", "mcpx_1.0.bin" | "Complex_4627.bin" | "xbox_hdd.qcow2") => "",
        ("xemu-dashboard", "xbox.xtf" | "xboxdash.xbe") => "C/",
        ("xemu-eeprom", "xbox_eeprom.bin") if file.size == 256 => "",
        ("xemu-alternatives", "Complex_4627.bin.ec00e31e" | "xbox_hdd.qcow2.8cd18e17") => ".variants/",
        ("xemu-alternatives", "Complex.bin" | "Complex_4627v1.03.bin" | "cromwell_1024.bin" |
            "mcpx-1.1.bin" | "xbox-3944.bin" | "xbox-4034.bin" | "xbox-4817.bin" |
            "xbox-5101.bin" | "xbox-5530.bin" | "xbox-5713.bin" | "xbox-5838.bin") => "",
        _ => return false,
    };
    file.source == format!("bios/Microsoft/Xbox/{dir}{}", file.name)
}

pub(crate) async fn xbox_collection(root: &Path) -> Result<PathBuf, &'static str> {
    let commit = &CATALOG.as_ref().ok_or(INVALID)?.commit;
    if !hex(commit, 40) { return Err(INVALID); }
    let directory = child(root, commit)?;
    for (group, count, folder) in [
        ("xemu-standard", 3, "Xbox"),
        ("xemu-alternatives", 13, "Variants"),
        ("xemu-dashboard", 2, "C"),
        ("xemu-eeprom", 1, "EEPROM"),
    ] {
        let group = find("xemu", group).filter(|g| g.files.len() == count).ok_or(INVALID)?;
        let folder = child(&directory, folder)?;
        resolve_into(group, &folder, &child(&directory, "incoming")?).await?;
    }
    Ok(directory)
}

fn approved(group: &Group, commit: &str) -> bool {
    let eden = group.preset == "eden";
    if group.files.is_empty()
        || group.files.len() > 512
        || group.requirement.is_empty()
        || (eden && (group.requirement != "Switch firmware" || group.files.len() < 80))
    {
        return false;
    }
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    group.files.iter().all(|entry| {
        let name = entry.name.to_ascii_lowercase();
        if source_url(commit, entry).is_none() || !names.insert(name.clone()) {
            return false;
        }
        total += entry.size;
        if total > 1024 << 20 {
            return false;
        }
        if group.preset == "xemu" { return xbox_member(group,entry); }
        if entry.source.starts_with("bios/Microsoft/Xbox/") { return false; }
        if eden {
            let hash = name
                .strip_suffix(".cnmt.nca")
                .or_else(|| name.strip_suffix(".nca"));
            hash.is_some_and(|id| hex(id, 32) && entry.sha256.starts_with(id))
                && entry.source
                    == format!(
                        "bios/Nintendo/Switch/nand/system/Contents/registered/{}",
                        entry.name
                    )
        } else {
            match name.rsplit_once('.').map(|(_, ext)| ext) {
                Some("cpt") => group.preset == "retroarch" && group.requirement == "sky.cpt"
                    && group.files.len() == 1 && entry.name == "sky.cpt"
                    && entry.source == "bios/Other/ScummVM/sky.cpt"
                    && entry.size == 419_427
                    && entry.sha256 == "4c457373415325ea039d7a3d4f1211f7bbedd83d5bf85b94afd14cb4bdd263d2",
                Some("pup") => {
                    group.files.len() == 1
                        && matches!(
                            (group.preset.as_str(), name.as_str()),
                            ("rpcs3", "ps3updat.pup") | ("vita3k", "psvupdat.pup" | "psp2updat.pup")
                        )
                }
                Some("bin" | "rom" | "sms") => !name.contains("key") && !name.contains("hdd"),
                _ => false,
            }
        }
    })
}

// Engine data from scummvm/scummvm@686cdd13, not the game's disk files.
pub(crate) fn sky_bytes(path: &Path) -> Option<Vec<u8>> {
    let file = find("retroarch", "sky.cpt")?.files.first()?;
    let bytes = super::read_exact_file(path, file.size)?;
    (super::digest(&bytes) == file.sha256).then_some(bytes)
}

pub(crate) fn find(preset: &str, missing: &str) -> Option<&'static Group> {
    if preset == "retroarch" {
        if let Some(group) = scummvm::group(missing) { return Some(group); }
    }
    let catalog = CATALOG.as_ref()?;
    let mut matches = catalog
        .groups
        .iter()
        .filter(|group| group.preset == preset && group.requirement.eq_ignore_ascii_case(missing));
    let group = matches.next()?;
    (matches.next().is_none() && approved(group, &catalog.commit)).then_some(group)
}

fn redirect_allowed(previous: &[Url], target: &Url) -> bool {
    previous.len() <= 3
        && previous.first().is_some_and(|first| {
            first.host_str() == Some("github.com")
                && first
                    .path()
                    .starts_with("/Abdess/retrobios/releases/download/large-files/")
        })
        && target.scheme() == "https"
        && target.username().is_empty()
        && target.password().is_none()
        && target.port().is_none()
        && target.fragment().is_none()
        && matches!(
            target.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
}

fn client() -> Result<Client, &'static str> {
    Client::builder()
        .user_agent("Aster/1.0")
        .https_only(true)
        .referer(false)
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::custom(|hop| {
            if redirect_allowed(hop.previous(), hop.url()) {
                hop.follow()
            } else {
                hop.error("Unexpected firmware redirect")
            }
        }))
        .build()
        .map_err(|_| "Could not start firmware download")
}

fn directory(path: &Path) -> bool {
    path.is_absolute()
        && !path.components().any(|c| matches!(c, Component::ParentDir))
        && path.ancestors().all(|p| plain_path(p) && p.is_dir())
}

fn child(root: &Path, name: &str) -> Result<PathBuf, &'static str> {
    if !directory(root) {
        return Err(CACHE);
    }
    let path = root.join(name);
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(CACHE),
    }
    directory(&path).then_some(path).ok_or(CACHE)
}

fn members(folder: &Path, group: &Group, complete: bool) -> Result<(), &'static str> {
    if !directory(folder) {
        return Err(CACHE);
    }
    let mut expected = group
        .files
        .iter()
        .map(|f| folder.join(&f.name))
        .collect::<BTreeSet<_>>();
    for file in fs::read_dir(folder).map_err(|_| CACHE)? {
        let path = file.map_err(|_| CACHE)?.path();
        if !expected.remove(&path) || !plain_path(&path) || !path.is_file() {
            return Err(CACHE);
        }
    }
    if complete && !expected.is_empty() {
        return Err(CACHE);
    }
    Ok(())
}

pub(crate) async fn resolve(group: &Group, cache_root: &Path) -> Result<Vec<PathBuf>, &'static str> {
    let group = find(&group.preset, &group.requirement).ok_or(INVALID)?;
    // Serialize callers sharing a group. Different members still transfer in parallel.
    let key = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(group).map_err(|_| INVALID)?)
    );
    let root = child(cache_root, &key)?;
    let folder = child(
        &root,
        if group.preset == "eden" {
            "registered"
        } else {
            "files"
        },
    )?;
    let incoming = child(&root, "incoming")?;
    resolve_into(group, &folder, &incoming).await
}

async fn resolve_into(group: &'static Group, folder: &Path, incoming: &Path) -> Result<Vec<PathBuf>, &'static str> {
    let _guard = RESOLVING.lock().await;
    let catalog = CATALOG.as_ref().ok_or(INVALID)?;
    let folder = folder.to_owned();
    members(&folder, group, false)?;
    let client = client()?;
    let mut jobs = Vec::new();
    for entry in &group.files {
        let url = if scummvm::group(&group.requirement).is_some_and(|g| std::ptr::eq(g, group)) {
            Url::parse(&scummvm::origin(entry).ok_or(INVALID)?).ok()
        } else {
            source_url(&catalog.commit, entry)
        }.ok_or(INVALID)?;
        let target = folder.join(&entry.name);
        let stage = incoming.join(&entry.name);
        let client = &client;
        jobs.push(async move {
            match fs::symlink_metadata(&target) {
                Ok(_) => {} // Verify all members together before handing off to the importer.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fetch::download(client, url, &stage, entry.size, &entry.sha256).await?;
                    if !directory(target.parent().ok_or(CACHE)?)
                        || !directory(stage.parent().ok_or(CACHE)?)
                        || !plain_path(&stage)
                        || !stage.is_file()
                    {
                        return Err(CACHE);
                    }
                    crate::emulator_bios::publish_file(&stage, &target, false).map_err(|_| CACHE)?;
                }
                Err(_) => return Err(CACHE),
            }
            Ok::<_, &'static str>(target)
        });
    }
    let paths = stream::iter(jobs)
        .buffered(PARALLEL)
        .try_collect::<Vec<_>>()
        .await?;
    tokio::task::spawn_blocking(move || {
        if !group
            .files
            .iter()
            .zip(&paths)
            .all(|(f, p)| fetch::verified(p, f.size, &f.sha256))
        {
            return Err(CACHE);
        }
        members(&folder, group, true)?;
        Ok(paths)
    })
    .await
    .map_err(|_| CACHE)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pinned_sky_engine_data_is_accepted() {
        let group = find("retroarch", "sky.cpt").unwrap();
        let commit = &CATALOG.as_ref().unwrap().commit;
        let mut copy: Group = serde_json::from_value(serde_json::to_value(group).unwrap()).unwrap();
        copy.files[0].sha256 = "0".repeat(64);
        assert!(!approved(&copy, commit));
        copy.files[0].sha256 = group.files[0].sha256.clone();
        copy.preset = "scummvm".into();
        assert!(!approved(&copy, commit));
    }

    #[test]
    fn embedded_groups_are_unique_and_xbox_extras_are_separate() {
        let catalog = CATALOG.as_ref().unwrap();
        for group in &catalog.groups {
            assert!(
                find(&group.preset, &group.requirement).is_some(),
                "{} {}",
                group.preset,
                group.requirement
            );
        }
        assert_eq!(catalog.groups.iter().filter(|g| g.preset=="xemu").map(|g|g.files.len()).sum::<usize>(),19);
        assert_eq!(find("eden", "Switch firmware").unwrap().files.len(),229);
        assert!(find("eden", "prod.keys").is_none());
        assert!(find("xemu", "xbox_hdd.qcow2").is_none());
        assert!(find("retroarch", "../bios7.bin").is_none());
        assert!(find("mesen", "bios7.bin").is_none());
    }

    #[test]
    fn only_release_assets_may_redirect_to_the_github_cdn() {
        let catalog = CATALOG.as_ref().unwrap();
        let ps3 = &find("rpcs3", "PS3UPDAT.PUP").unwrap().files[0];
        let release = source_url(&catalog.commit, ps3).unwrap();
        assert_eq!(release.host_str(), Some("github.com"));
        assert!(release.path().ends_with(ps3.asset.as_deref().unwrap()));
        let raw = source_url(
            &catalog.commit,
            &find("mesen", "disksys.rom, FdsBios.bin").unwrap().files[0],
        )
        .unwrap();
        assert!(raw.path().contains(&format!("/{}/bios/", catalog.commit)));
        assert!(raw.path().contains("Famicom%20Disk%20System/"));
        let cdn = Url::parse("https://release-assets.githubusercontent.com/download?sig=test").unwrap();
        assert!(!redirect_allowed(&[raw], &cdn));
        assert!(redirect_allowed(std::slice::from_ref(&release), &cdn));
        for unsafe_url in [
            "http://objects.githubusercontent.com/file",
            "https://objects.githubusercontent.com.attacker.test/file",
            "https://someone@objects.githubusercontent.com/file",
            "https://release-assets.githubusercontent.com:8443/file",
        ] {
            assert!(!redirect_allowed(
                std::slice::from_ref(&release),
                &Url::parse(unsafe_url).unwrap()
            ));
        }
        assert!(!redirect_allowed(&vec![release; 4], &cdn));
    }

    #[test]
    fn rejects_path_aliases_and_forged_switch_members() {
        let mut catalog: Catalog =
            serde_json::from_str(include_str!("../../retrobios-downloads.json")).unwrap();
        let eden = catalog.groups.iter_mut().find(|g| g.preset == "eden").unwrap();
        eden.files[0].sha256 = "0".repeat(64);
        assert!(!approved(eden, &catalog.commit));
        for name in ["..", "CON.bin", "a.bin:ads", "x/y.rom", "LPT1.bin", "x.bin."] {
            assert!(!filename(name));
        }
    }

    #[test]
    fn incomplete_or_contaminated_folders_never_reach_the_importer() {
        let group = find("retroarch", "bios7.bin").unwrap();
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!("aster-group-{:032x}", u128::from_le_bytes(nonce)));
        fs::create_dir(&root).unwrap();
        assert!(members(&root, group, false).is_ok());
        assert!(members(&root, group, true).is_err());
        let target = root.join(&group.files[0].name);
        fs::write(&target, b"example").unwrap();
        assert!(members(&root, group, true).is_ok());
        assert!(!fetch::verified(
            &target,
            group.files[0].size,
            &group.files[0].sha256
        ));
        let extra = root.join("extra.part");
        fs::write(&extra, b"partial").unwrap();
        assert!(members(&root, group, false).is_err());
        assert!(members(&root, group, true).is_err());
        fs::remove_file(extra).unwrap();
        fs::remove_file(target).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
