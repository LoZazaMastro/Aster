//! Data for the ScummVM core shipped with Aster's RetroArch 1.22.2 package.
//! A newer daily bundle can contain incompatible themes and translations.
//! Keep upstream ZIPs intact. Do not write to scummvm.ini or the games folder.
use super::{child, directory, fetch, Entry, Group};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub(crate) const COMMON: &str = "ScummVM 686cdd13";
pub(crate) const CJK: &str = "fonts-cjk.dat";
const COMMIT: &str = "686cdd13719b92554fa46b264c512ca7deec7a96";

// See backends/platform/libretro/scripts/bundle_datafiles.sh and engine_data_core.mk.
// This list does not include optional soundfonts or data specific to other games.
#[rustfmt::skip]
const DATA: &[(&str, u64, &str)] = &[
    ("backends/vkeybd/packs/vkeybd_default.zip", 184946, "2704048b87cc4a0915cdbffa98cd7b4ba7a195a96a76c57d5912fbcc24cc2cd2"),
    ("dists/engine-data/achievements.dat", 249239, "6f5394edee3a2ed9165d1ac0611a5e02aabe40e7ceca9e51926d01b23f157493"),
    ("dists/engine-data/classicmacfonts.dat", 626103, "d33aa56fbbe119a1567a843df9bb759cb6589f236926b93a78dc033b2f4221d1"),
    ("dists/engine-data/encoding.dat", 179670, "175689478e2acfe66a106e2df53c5707c49271183cfc7b5e65cd05c6b65c57f8"),
    ("dists/engine-data/fonts-cjk.dat", 38277312, "96900e574f5f7b100b63b538f74ac7c8a6ae0f56b5a2fc4131fb070a4d914a7e"),
    ("dists/engine-data/fonts.dat", 8649222, "3ea2423230a97225f93f7b7606f2cd5b9527d1ae383ff998c84088bc87b29f92"),
    ("dists/engine-data/helpdialog.zip", 207764, "9ff3c7964a63b18ffa0e9cfcf60d4d8b4a77d7a583b2e66173716a825c777f81"),
    ("dists/engine-data/macgui.dat", 65656, "5e55c29903809bf5297a28fee22e203b6dc6f56240900036b9bd8036c0a67660"),
    ("dists/pred.dic", 126481, "cd367e0ef51fe79dae4b90cef9c7bf1566e092419ebec6a625d7a666d7b97287"),
    ("gui/themes/gui-icons.dat", 3300128, "62defbfaf65b4c8bbec8220fc8f1fbf0e88be611befa04e9e9cb60622b52f2da"),
    ("gui/themes/residualvm.zip", 93360, "ef94d4a3ff1551fe6cc20fa8669fb55760fe48d2eb0f92e9197d8095a6eb2aaf"),
    ("gui/themes/scummclassic.zip", 15872, "cc5eee40ea5b231dfc564f1bfb07e20d027afea31e53c90f6e410df828a042e3"),
    ("gui/themes/scummmodern.zip", 64149, "e8c5669d79b0b83ded568f468fb21ed77f62a3c40fc74514dc78a5d558684ade"),
    ("gui/themes/scummremastered.zip", 92714, "9a60b2459d567ef3883a2c4ae335d664b9526482c6533579e933ea165e3afcd2"),
    ("gui/themes/shaders.dat", 657234, "1e7839515c92b0e55198a6c96666dcd369ac3d4efab0190a265d244fda65f9e9"),
    ("gui/themes/translations.dat", 3191299, "9ea73892112d4ddf6123c2f8d53b4cce8a7130c4c6655f37527231f37eb371d0"),
];

pub(crate) fn compatible(core: &Path) -> bool {
    fetch::verified(
        core,
        111_660_544,
        "73f0923497e5cd01903068f2ed8da36ee034d9a3476aad21dcd31ac954897922",
    )
}

pub(crate) fn cjk_language(language: &str) -> bool {
    let code = language.trim().split(['-', '_']).next().unwrap_or_default();
    ["zh", "ja", "ko"]
        .iter()
        .any(|key| code.eq_ignore_ascii_case(key))
}

pub(crate) fn cjk_title(title: &str) -> bool {
    title.chars().any(|c| {
        matches!(c,
            '\u{1100}'..='\u{11ff}' | '\u{3040}'..='\u{318f}' | '\u{3400}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff66}'..='\u{ff9f}'
            | '\u{20000}'..='\u{2ffff}'
        )
    })
}

pub(crate) fn group(requirement: &str) -> Option<&'static Group> {
    static GROUPS: LazyLock<[Group; 2]> = LazyLock::new(|| {
        [COMMON, CJK].map(|key| Group {
            preset: "retroarch".into(),
            requirement: key.into(),
            files: DATA
                .iter()
                .filter_map(|&(source, size, hash)| {
                    let name = source.rsplit('/').next()?;
                    ((key == CJK) == (name == CJK)).then(|| Entry {
                        name: name.into(),
                        source: source.into(),
                        size,
                        sha256: hash.into(),
                        asset: None,
                    })
                })
                .collect(),
        })
    });
    GROUPS.iter().find(|g| g.requirement == requirement)
}

pub(super) fn origin(entry: &Entry) -> Option<String> {
    let &(path, _, _) = DATA.iter().find(|&&(path, size, hash)| {
        entry.asset.is_none()
            && path == entry.source
            && size == entry.size
            && hash == entry.sha256
            && path.rsplit('/').next() == Some(&entry.name)
    })?;
    Some(format!(
        "https://raw.githubusercontent.com/scummvm/scummvm/{COMMIT}/{path}"
    ))
}

#[derive(Debug, PartialEq)]
pub(crate) enum Status {
    Present,
    Added,
    Missing,
    Protected,
}

fn folder(entry: &Entry) -> &'static str {
    if entry.source.starts_with("gui/themes/") {
        "theme"
    } else {
        "extra"
    }
}

// Check existing parents before descending. A missing component is fine;
// a link, a file in place of a directory or an unreadable path is not.
fn available(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(_) => directory(path),
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

pub(crate) fn prepare(system: &Path, key: &str, paths: Option<&[PathBuf]>) -> Status {
    let Some(group) = group(key) else {
        return Status::Protected;
    };
    install(system, &group.files, paths).unwrap_or(Status::Protected)
}

fn install(system: &Path, entries: &[Entry], paths: Option<&[PathBuf]>) -> Option<Status> {
    let root = system.parent()?;
    let base = system.join("scummvm");
    if !directory(root) || !available(system) || !available(&base) {
        return None;
    }
    let mut missing = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let dir = base.join(folder(entry));
        if !available(&dir) {
            return None;
        }
        let file = dir.join(&entry.name);
        match fs::symlink_metadata(&file) {
            Ok(_) if fetch::verified(&file, entry.size, &entry.sha256) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => missing.push((index, entry)),
            _ => return None,
        }
    }
    if missing.is_empty() {
        return Some(Status::Present);
    }
    let Some(paths) = paths else {
        return Some(Status::Missing);
    };
    if paths.len() != entries.len() {
        return None;
    }
    // Recheck the ordered results after the asynchronous cache pass and before
    // publishing anything. No directory is created for incomplete downloads.
    let mut pending = Vec::new();
    for (index, entry) in missing {
        let file = &paths[index];
        if file.file_name()?.to_str()? != entry.name || !directory(file.parent()?) {
            return None;
        }
        let bytes = super::super::read_exact_file(file, entry.size)?;
        if super::super::digest(&bytes) != entry.sha256 {
            return None;
        }
        pending.push((entry, bytes));
    }
    let system = child(root, "system").ok()?;
    let base = child(&system, "scummvm").ok()?;
    for (entry, bytes) in pending {
        let dir = child(&base, folder(entry)).ok()?;
        crate::bios_folder::publish_bios(&dir.join(&entry.name), &bytes, || {
            if directory(&dir) {
                Ok(false)
            } else {
                Err(io::ErrorKind::InvalidInput.into())
            }
        })
        .ok()?;
    }
    Some(Status::Added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_core_assets_are_pinned() {
        let common = group(COMMON).unwrap();
        assert_eq!(common.files.len(), 15);
        assert_eq!(
            common.files.iter().filter(|e| folder(e) == "theme").count(),
            7
        );
        let cjk = group(CJK).unwrap();
        assert_eq!(cjk.files.len(), 1);
        assert_eq!(cjk.files[0].name, CJK);
        let mut names = std::collections::BTreeSet::new();
        for entry in common.files.iter().chain(&cjk.files) {
            assert!(names.insert(&entry.name));
            assert!(origin(entry).is_some());
            assert!(matches!(
                entry.name.rsplit('.').next(),
                Some("dat" | "zip" | "dic")
            ));
        }
        let entry = &cjk.files[0];
        let mut altered = Entry {
            name: entry.name.clone(),
            source: entry.source.clone(),
            asset: None,
            sha256: entry.sha256.clone(),
            size: entry.size + 1,
        };
        assert!(origin(&altered).is_none());
        altered.size = entry.size;
        altered.name = "../fonts-cjk.dat".into();
        assert!(origin(&altered).is_none());
    }

    #[test]
    fn cjk_is_optional_and_detected_from_language_or_title() {
        for language in ["ja", "KO-kr", "zh_Hant"] {
            assert!(cjk_language(language));
        }
        for language in ["", "en", "japanese", "it-IT"] {
            assert!(!cjk_language(language));
        }
        for title in ["テスト", "한글", "冒險"] {
            assert!(cjk_title(title));
        }
        assert!(!cjk_title("Beneath a Steel Sky"));
    }

    #[test]
    fn stages_only_complete_groups_and_preserves_overrides() {
        let root = std::env::temp_dir().join(format!(
            "aster-data-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&root).unwrap();
        let data = b"demo";
        let entries =
            ["gui/themes/demo.zip", "dists/engine-data/example.dat"].map(|source| Entry {
                name: source.rsplit('/').next().unwrap().into(),
                source: source.into(),
                asset: None,
                size: data.len() as u64,
                sha256: super::super::super::digest(data),
            });
        let paths = entries.each_ref().map(|e| root.join(&e.name));
        let system = root.join("system");
        let theme = system.join("scummvm/theme/demo.zip");
        let extra = system.join("scummvm/extra/example.dat");
        assert!(!compatible(&paths[0]));
        assert_eq!(install(&system, &entries, None), Some(Status::Missing));
        fs::write(&paths[0], data).unwrap();
        fs::write(&paths[1], b"bad!").unwrap();
        assert_eq!(install(&system, &entries, Some(&paths)), None);
        assert!(!system.exists());
        fs::write(&paths[1], data).unwrap();
        assert_eq!(
            install(&system, &entries, Some(&paths)),
            Some(Status::Added)
        );
        assert_eq!(fs::read(&theme).unwrap(), data);
        assert_eq!(fs::read(&extra).unwrap(), data);
        assert_eq!(install(&system, &entries, None), Some(Status::Present));
        fs::write(&theme, b"mine").unwrap();
        assert_eq!(install(&system, &entries, Some(&paths)), None);
        assert_eq!(fs::read(&theme).unwrap(), b"mine");
        fs::remove_dir_all(&root).unwrap();
    }
}
