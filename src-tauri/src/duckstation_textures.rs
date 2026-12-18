//! DuckStation's HD texture packs for PlayStation games. The big archive.org collection of them asks for an
//! account, so Aster keeps a short catalogue of the public ones whose contents were read (8 Dec 2026): each
//! archive holds a folder named by the disc's serial (`SLUS-00774`), with `replacements` or the older
//! `vram-write-*.png` files and the pack's own `config.yaml`. The folder goes, whole, in DuckStation's
//! `textures` folder, and DuckStation loads it once the texture cache and the replacements are on.

use super::{emulator_ini, plain_path, Index, Pack};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Serial (the folder's name), archive.org item, file, what the player reads, size, SHA-1.
/// Metal Gear Solid's archive holds both discs; each disc is its own entry, and installing one places its own folder.
const CATALOG: &[(&str, &str, &str, &str, u64, &str)] = &[
    ("SLUS-00922", "textures_duckstation", "textures/Dino Crisis (USA) [HD Texture Pack by IceBullet v20241213].7z",
        "Dino Crisis HD · IceBullet", 882_232_073, "d4be4374ef26c98f3bb6a4f8fb226555ee1965dc"),
    ("SLUS-00551", "textures_duckstation", "textures/Resident Evil - Director's Cut (USA) [HD Texture Pack by Crazy Ivan v20220726].7z",
        "Resident Evil Director's Cut HD · Crazy Ivan", 2_111_237_096, "cdc4912d64701976471e65872f2c147d7a79e784"),
    ("SLUS-00707", "textures_duckstation", "textures/Silent Hill (USA) [HD Texture Pack by IceBullet v20241207].7z",
        "Silent Hill HD · IceBullet", 1_920_644_143, "f1935f5d4dda71e3d4be3e16438ca9e69f967e65"),
    ("SLUS-00598", "bl4ckh4nd-psx", "Gex 2 Enter the Gecko (Duckstation).7z", "Gex: Enter the Gecko HD", 980_074_075, "6eb9c6edfba62ac360c4a222a983dc9f9d0ba0ed"),
    ("SLUS-00594", "bl4ckh4nd-psx", "Metal Gear Solid (Duckstation).7z", "Metal Gear Solid HD", 1_312_606_445, "d6a181149ed413ffebfd133be6be871c47795508"),
    ("SLUS-00776", "bl4ckh4nd-psx", "Metal Gear Solid (Duckstation).7z", "Metal Gear Solid HD", 1_312_606_445, "d6a181149ed413ffebfd133be6be871c47795508"),
    ("SLUS-00620", "bl4ckh4nd-psx", "Need for Speed III Hot Pursuit (Duckstation).7z", "Need for Speed III: Hot Pursuit HD", 458_682_663, "0a4bf21183325e0882a56ff76759502819bb531a"),
    ("SLUS-00582", "bl4ckh4nd-psx", "Nightmare Creatures (Duckstation).7z", "Nightmare Creatures HD", 3_144_913_404, "e774553c8538eb98db610f24b49ee6b81df261af"),
    ("SLUS-00902", "bl4ckh4nd-psx", "Silent Bomber (Duckstation).7z", "Silent Bomber HD", 417_994_484, "8ab6a627491d27953bf4d44859d8bdc49d9d31e0"),
    ("SLUS-00875", "bl4ckh4nd-psx", "Spider-Man (Duckstation).7z", "Spider-Man HD", 629_857_995, "03cea799bcb5472c8932623fabaca418a316000c"),
    ("SLUS-00372", "bl4ckh4nd-psx", "Star Gladiator (Duckstation).7z", "Star Gladiator HD", 487_108_195, "4e7af592635432c478edccf208e4e4b7e9a74990"),
    ("SLUS-00787", "bl4ckh4nd-psx", "T'ai Fu Wrath of the Tiger (Duckstation).7z", "T'ai Fu: Wrath of the Tiger HD", 983_523_569, "7d1fc6519c73836f2f3fa920181fbd57d9bc933b"),
    ("SLUS-00213", "bl4ckh4nd-psx", "Tekken 2 (Duckstation).7z", "Tekken 2 HD", 415_887_736, "27fbf1ff95d22ab32de87785125d968a32c23bc4"),
    ("SLUS-00402", "bl4ckh4nd-psx", "Tekken 3 (Duckstation).7z", "Tekken 3 HD", 766_232_801, "06cad3293867be9f0e90a4d75ab69432a6f67f28"),
    ("SLUS-00774", "bl4ckh4nd-psx", "X-Men Mutant Academy (Duckstation).7z", "X-Men: Mutant Academy HD", 105_893_252, "ba5afbd6c80448e37b48fa187f17e61615ed5ed5"),
    ("SLUS-01382", "bl4ckh4nd-psx", "X-Men Mutant Academy 2 (Duckstation).7z", "X-Men: Mutant Academy 2 HD", 147_511_032, "b6cbffc52085b6403fcc6aff8cbeab8295e0426b"),
];

/// The catalogue as the list of packs by serial.
pub(super) fn index() -> Index {
    let mut packs = Index::new();
    for &(serial, item, file, _, size, sha1) in CATALOG {
        packs.entry(serial.to_owned()).or_default().push(Pack { name: file.to_owned(), size, sha1: sha1.to_owned(), item: Some(item.to_owned()) });
    }
    packs
}

/// What the player reads for one of the catalogue's files.
pub(super) fn label(file: &str) -> Option<&'static str> {
    CATALOG.iter().find(|entry| entry.2 == file).map(|entry| entry.3)
}

fn settings(root: &Path) -> PathBuf { root.join("settings.ini") }

/// `textures` in DuckStation's folder, or the folder its settings name instead.
pub(super) fn textures(root: &Path) -> PathBuf {
    let chosen = fs::read_to_string(settings(root)).ok()
        .and_then(|text| emulator_ini::value(&text, "Folders", "Textures").map(str::trim).filter(|value| !value.is_empty()).map(PathBuf::from));
    match chosen {
        Some(path) if path.is_absolute() => path,
        Some(path) => root.join(path),
        None => root.join("textures"),
    }
}

/// Beside the game's folder, not inside it: the folder is the pack exactly as its archive has it.
pub(super) fn marker(textures: &Path, serial: &str) -> PathBuf { textures.join(format!(".aster-texture-pack-{serial}.json")) }

/// The switches DuckStation needs: the texture cache (without it the newer `texupload` packs are ignored),
/// the texture replacements and the older whole-upload (`vram-write`) replacements.
const SWITCHES: [(&str, &str); 3] = [
    ("GPU", "EnableTextureCache"),
    ("TextureReplacements", "EnableTextureReplacements"),
    ("TextureReplacements", "EnableVRAMWriteReplacements"),
];

pub(super) fn loading_on(root: &Path) -> bool {
    fs::read_to_string(settings(root)).is_ok_and(|text| SWITCHES.iter().all(|&(section, key)| emulator_ini::value(&text, section, key)
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))))
}

pub(super) fn turn_on(root: &Path) -> bool {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = settings(root);
    if !super::ppsspp::safe_path(&path) || !plain_path(&path) { return false; }
    if loading_on(root) { return true; }
    // Aster writes the first settings.ini when it installs DuckStation (with the pad's defaults): a missing one is
    // not made here, and one that cannot be read as text is left exactly as it is. The pack then shows as off.
    let Ok(before) = fs::read_to_string(&path) else { return false; };
    let mut text = before.clone();
    for (section, key) in SWITCHES {
        if emulator_ini::set_or_add(&mut text, section, key, "true").is_none() { return false; }
    }
    let temporary = root.join(format!(".settings.aster-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let Ok(mut file) = fs::OpenOptions::new().write(true).create_new(true).open(&temporary) else { return false; };
    let written = file.write_all(text.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    if written.is_err() || !plain_path(&path) || !fs::read_to_string(&path).is_ok_and(|current| current == before)
        || fs::rename(&temporary, &path).is_err()
    {
        let _ = fs::remove_file(temporary);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_is_whole_and_names_each_disc() {
        let packs = index();
        assert_eq!(packs.values().map(Vec::len).sum::<usize>(), CATALOG.len());
        for (serial, list) in &packs {
            assert_eq!(serial.len(), 10);
            assert_eq!(serial.as_bytes()[4], b'-');
            for pack in list {
                assert_eq!(pack.sha1.len(), 40);
                assert!(pack.sha1.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
                assert!(pack.size > 0 && pack.item.is_some() && label(&pack.name).is_some());
            }
        }
        assert_eq!(packs["SLUS-00594"][0], packs["SLUS-00776"][0]);
    }

    #[test]
    fn the_textures_folder_follows_duckstation_settings() {
        let root = std::env::temp_dir().join(format!("aster-duckstation-textures-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert_eq!(textures(&root), root.join("textures"));
        fs::write(settings(&root), "[Folders]\nTextures = packs\n").unwrap();
        assert_eq!(textures(&root), root.join("packs"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn every_switch_is_turned_on_and_the_rest_is_kept() {
        let root = std::env::temp_dir().join(format!("aster-duckstation-switches-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert!(!turn_on(&root) && !settings(&root).exists());
        fs::write(settings(&root), "[GPU]\nResolutionScale = 4\nEnableTextureCache = false\n").unwrap();
        assert!(!loading_on(&root));
        assert!(turn_on(&root));
        let text = fs::read_to_string(settings(&root)).unwrap();
        assert!(loading_on(&root) && text.contains("ResolutionScale = 4"));
        // A settings file that is not text is never replaced by the three switches alone.
        fs::write(settings(&root), [0xff, 0xfe, 0x00, 0x5b]).unwrap();
        assert!(!turn_on(&root));
        assert_eq!(fs::read(settings(&root)).unwrap(), vec![0xff, 0xfe, 0x00, 0x5b]);
        let _ = fs::remove_dir_all(&root);
    }
}
