//! Match local BIOS copies against RetroBIOS metadata and fetch pinned system files.
pub(crate) mod catalog;
mod fetch;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Identity {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Catalogue {
    files: Vec<Identity>,
}

static CATALOGUE: LazyLock<Option<Catalogue>> = LazyLock::new(||
    serde_json::from_str(include_str!("../retrobios-fingerprints.json")).ok()
);

fn basename(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && !name.starts_with('.')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

fn digest(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

fn read_exact_file(path: &Path, size: u64) -> Option<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || crate::replaced_media::reparse_point(&metadata) || metadata.len() != size { return None; }
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(size + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == size).then_some(bytes)
}

fn stage(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let folder = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    if !folder.ancestors().all(crate::emulators::rom_discovery::plain_path) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut nonce = [0; 8];
    getrandom::getrandom(&mut nonce).map_err(|_| std::io::ErrorKind::Other)?;
    let temp = folder.join(format!(".aster-firmware-{:016x}.part", u64::from_le_bytes(nonce)));
    let file = fs::File::create_new(&temp)?;
    let stage_path = temp.clone();
    let result = (move || {
        let mut file = file;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        crate::emulator_bios::publish_file(&stage_path, path, false)
    })();
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}

/// Add private cache aliases for recognised, renamed dumps. Emulator-specific validation and
/// destination selection still run on the aliases, and the player's source files stay in place.
pub(crate) fn stage_aliases(files: &[PathBuf], cache: &Path) -> Vec<PathBuf> {
    let Some(catalogue) = CATALOGUE.as_ref() else { return Vec::new(); };
    let mut sizes: BTreeMap<u64, Vec<&Identity>> = BTreeMap::new();
    for entry in &catalogue.files {
        if basename(&entry.name) && (1..=8 << 20).contains(&entry.size) {
            sizes.entry(entry.size).or_default().push(entry);
        }
    }
    let mut ready = BTreeSet::new();
    let mut budget = 256_u64 << 20;
    for file in files {
        let Ok(metadata) = fs::symlink_metadata(file) else { continue; };
        let Some(entries) = sizes.get(&metadata.len()) else { continue; };
        if !metadata.is_file() || crate::replaced_media::reparse_point(&metadata) { continue; }
        let Some(left) = budget.checked_sub(metadata.len()) else { break; };
        budget = left;
        let Some(bytes) = read_exact_file(file, metadata.len()) else { continue; };
        let hash = digest(&bytes);
        let Some(entry) = entries.iter().find(|entry| entry.sha256 == hash) else { continue; };
        if file.file_name().is_some_and(|name| name.eq_ignore_ascii_case(&entry.name)) { continue; }
        let target = cache.join(hash).join(&entry.name);
        if ready.contains(&target) { continue; }
        if read_exact_file(&target, metadata.len()).as_deref() == Some(bytes.as_slice())
            || stage(&target, &bytes).is_ok()
        {
            ready.insert(target);
        }
    }
    ready.into_iter().collect()
}

/// A manual import can point at a single renamed file, outside the shared BIOS
/// folder. Return a destination name only for a complete catalogue match.
pub(crate) fn local_name(path: &Path, size: u64, budget: &mut u64) -> Option<&'static str> {
    let catalogue = CATALOGUE.as_ref()?;
    if !(1..=8 << 20).contains(&size) || !catalogue.files.iter().any(|entry| entry.size == size) {
        return None;
    }
    *budget = budget.checked_sub(size)?;
    let hash = digest(&read_exact_file(path, size)?);
    unique_name(catalogue, size, &hash)
}

fn unique_name<'a>(catalogue: &'a Catalogue, size: u64, hash: &str) -> Option<&'a str> {
    let mut matched = catalogue.files.iter().filter(|entry| entry.size == size && entry.sha256 == hash);
    let name = &matched.next()?.name;
    (basename(name) && matched.all(|other| other.name == *name)).then_some(name.as_str())
}

pub(crate) fn matches_named_file(path: &Path, name: &str) -> bool {
    let Some(catalogue) = CATALOGUE.as_ref() else { return false; };
    let bytes = fs::symlink_metadata(path).ok().filter(|metadata| metadata.len() == 512 * 1024)
        .and_then(|metadata| read_exact_file(path, metadata.len()));
    let Some(bytes) = bytes else { return false; };
    let hash = digest(&bytes);
    catalogue.files.iter().any(|entry| entry.name.eq_ignore_ascii_case(name) && entry.sha256 == hash)
}

pub(crate) struct Package {
    pub preset: &'static str,
    pub filename: &'static str,
    id: &'static str,
}

pub(crate) const PACKAGES: &[Package] = &[
    Package { preset: "xemu", filename: "mcpx_1.0.bin", id: "xemu-mcpx" },
    Package { preset: "xemu", filename: "Complex_4627.bin", id: "xemu-complex-4627" },
    Package { preset: "xemu", filename: "xbox_hdd.qcow2", id: "xemu-empty-disk" },
];

#[derive(Deserialize)]
struct Pin {
    version: String,
    url: String,
    size: u64,
    sha256: String,
}

fn package_pin(package: &Package) -> Option<Pin> {
    let pins: serde_json::Value = serde_json::from_str(include_str!("../external-binaries.json")).ok()?;
    let pin: Pin = serde_json::from_value(pins.get(package.id)?.clone()).ok()?;
    let url = reqwest::Url::parse(&pin.url).ok()?;
    (package_source(&url, &pin.version, package.filename) && basename(&pin.version)
        && !pin.url.contains("/latest/")
        && (1..=16 << 20).contains(&pin.size) && pin.sha256.len() == 64
        && pin.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        && basename(package.filename)).then_some(pin)
}

fn asset_host(url: &reqwest::Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
        && url.port().is_none()
        && matches!(url.host_str(), Some("github.com" | "release-assets.githubusercontent.com" |
            "objects.githubusercontent.com"))
}

fn package_source(url: &reqwest::Url, version: &str, filename: &str) -> bool {
    match filename {
        "xbox_hdd.qcow2" => asset_host(url) && url.host_str() == Some("github.com")
            && url.query().is_none() && url.fragment().is_none()
            && url.path() == format!("/xemu-project/xemu-dashboard/releases/download/{version}/{filename}"),
        "mcpx_1.0.bin" | "Complex_4627.bin" => {
            url.scheme() == "https" && url.host_str() == Some("raw.githubusercontent.com")
                && url.username().is_empty() && url.password().is_none() && url.port().is_none()
                && url.query().is_none() && url.fragment().is_none()
                && version.len() == 40 && version.bytes().all(|byte| byte.is_ascii_hexdigit())
                && url.path() == format!("/Abdess/retrobios/{version}/bios/Microsoft/Xbox/{filename}")
        }
        _ => false,
    }
}

pub(crate) fn package_path(folder: &Path, package: &Package) -> Option<PathBuf> {
    let pin = package_pin(package)?;
    let path = folder.join(&pin.version).join(package.filename);
    let bytes = read_exact_file(&path, pin.size)?;
    (digest(&bytes) == pin.sha256).then_some(path)
}

pub(crate) async fn download(folder: &Path, package: &Package) -> Result<(), &'static str> {
    if package_path(folder, package).is_some() { return Ok(()); }
    let pin = package_pin(package).ok_or("Firmware source is not pinned")?;

    let filename = package.filename;
    let client = reqwest::Client::builder().https_only(true).user_agent("Aster/0.1")
        .timeout(Duration::from_secs(60)).redirect(reqwest::redirect::Policy::custom(move |redirect| {
            if redirect.previous().len() >= 4 || filename != "xbox_hdd.qcow2"
                || !asset_host(redirect.url()) || !matches!(redirect.url().host_str(),
                    Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")) {
                return redirect.error("Unexpected firmware redirect");
            }
            redirect.follow()
        })).build().map_err(|_| "Could not start firmware download")?;
    let mut reply = client.get(&pin.url).send().await.map_err(|_| "Firmware download failed")?
        .error_for_status().map_err(|_| "Firmware download failed")?;
    if reply.content_length().is_some_and(|length| length != pin.size) {
        return Err("Firmware size does not match");
    }
    let mut bytes = Vec::with_capacity(pin.size as usize);
    while let Some(chunk) = reply.chunk().await.map_err(|_| "Firmware download failed")? {
        if bytes.len().saturating_add(chunk.len()) as u64 > pin.size { return Err("Firmware size does not match"); }
        bytes.extend(chunk);
    }
    if bytes.len() as u64 != pin.size || digest(&bytes) != pin.sha256 { return Err("Firmware checksum does not match"); }
    let path = folder.join(pin.version).join(package.filename);
    tokio::task::spawn_blocking(move || stage(&path, &bytes)).await
        .map_err(|_| "Could not save firmware")?.map_err(|_| "Could not save firmware")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_alias_requires_one_safe_name_for_the_exact_bytes() {
        let hash = digest(b"synthetic firmware");
        let entry = |name: &str| Identity { name: name.into(), size: 18, sha256: hash.clone() };
        let mut catalogue = Catalogue { files: vec![entry("example.bin")] };
        assert_eq!(unique_name(&catalogue, 18, &hash), Some("example.bin"));
        assert_eq!(unique_name(&catalogue, 17, &hash), None);
        assert_eq!(unique_name(&catalogue, 18, &digest(b"synthetic firmwarE")), None);
        catalogue.files.push(entry("other.bin"));
        assert_eq!(unique_name(&catalogue, 18, &hash), None);
        catalogue.files = vec![entry("../outside.bin")];
        assert_eq!(unique_name(&catalogue, 18, &hash), None);
    }

    #[test]
    fn only_known_https_hosts_can_serve_the_pin() {
        for package in PACKAGES { assert!(package_pin(package).is_some()); }
        for url in ["http://github.com/x", "https://github.com.example.com/x",
                    "https://github.com:444/x", "https://name@github.com/x"] {
            assert!(!asset_host(&reqwest::Url::parse(url).unwrap()));
        }
        let firmware = &PACKAGES[0];
        let pin = package_pin(firmware).unwrap();
        let raw = reqwest::Url::parse(&pin.url).unwrap();
        assert!(package_source(&raw, &pin.version, firmware.filename));
        assert!(!package_source(&raw, "main", firmware.filename));
        assert!(!package_source(&raw, &pin.version, "Complex_4627.bin"));
        assert!(!package_source(&raw, &pin.version, "xbox_hdd.qcow2"));
        for address in [pin.url.replace("Abdess/retrobios", "other/retrobios"), pin.url.replace(&pin.version, "main")] {
            assert!(!package_source(&reqwest::Url::parse(&address).unwrap(), &pin.version, firmware.filename));
        }
    }

    #[test]
    fn catalogue_is_local_safe_and_has_verified_regional_ps1_names() {
        let files = &CATALOGUE.as_ref().unwrap().files;
        assert!(files.iter().all(|entry| basename(&entry.name) && entry.sha256.len() == 64));
        for name in ["scph5500.bin", "scph5501.bin", "scph5502.bin"] {
            assert!(files.iter().any(|entry| entry.name == name && entry.size == 524_288));
        }
        for firmware in PACKAGES.iter().filter(|package| package.filename.ends_with(".bin")) {
            let pin = package_pin(firmware).unwrap();
            assert!(files.iter().any(|entry| entry.name.eq_ignore_ascii_case(firmware.filename)
                && entry.size == pin.size && entry.sha256 == pin.sha256));
        }
        assert!(!basename("../scph5500.bin"));
        assert!(!basename("disk:alias"));
    }
}
