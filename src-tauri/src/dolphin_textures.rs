//! Dolphin's HD texture packs. Unlike PCSX2's and PPSSPP's, they are not kept together in one archive.org
//! item: each sits in an item of its own, under a name that seldom says the game. So Aster keeps a short
//! catalogue of packs whose contents were read: each archive holds a folder named by the game's ID (the
//! six letters of the disc, or its first three for every region), which goes in `User/Load/Textures`.
//! Dolphin loads it once `HiresTextures` is on in `GFX.ini`.

use super::{emulator_ini, plain_path, Index, Pack};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Key (the folder's name), archive.org item, file, what the player reads, size, SHA-1.
/// For a game with several packs the one Aster offers first comes first.
const CATALOG: &[(&str, &str, &str, &str, u64, &str)] = &[
    ("GAF", "achd-v-25", "ACHD V25 + Deluxe.zip", "Animal Crossing HD · v25 Deluxe", 275_639_668, "abc0961ebfc257ca1c1a7bb242a2e8dccbcb9d6c"),
    ("GAF", "achd-v-25", "ACHD V25.zip", "Animal Crossing HD · v25", 167_675_826, "72f1e02a8858b633489240f6146b99319681579a"),
    ("GGTE01", "chibi-robo-hd", "chibi.zip", "Chibi-Robo! HD", 236_612_500, "2a4253c9f96465ede1df960d6ded6c2b5eab4e0c"),
    ("RMG", "smg-hd", "SMG1 HD Textures 4x-1080p DDS.7z", "Super Mario Galaxy HD · 1080p DDS", 188_446_251, "3619fe6809f30b48e311219462cc5345faaea58f"),
    ("RMG", "smg-hd", "SMG1 HD Textures Full Size DDS.7z", "Super Mario Galaxy HD · full size DDS", 595_044_361, "e8915086c7297390873499228509bd272a05c4b9"),
    ("RMG", "smg-hd", "SMG1 HD Textures Full Size PNG.7z", "Super Mario Galaxy HD · full size PNG", 1_284_659_058, "14f6069eef8c79588ebc4e0bb8db3ea18a238aad"),
    ("SB4", "smg-hd", "SMG2 HD Textures 4x-1080p DDS.7z", "Super Mario Galaxy 2 HD · 1080p DDS", 182_269_692, "c01c886038570f6e17c0a23b998609b82524a4eb"),
    ("SB4", "smg-hd", "SMG2 HD Textures Full Size DDS.7z", "Super Mario Galaxy 2 HD · full size DDS", 579_420_501, "515df2e4aea7f8cb7e5b63b9851120e75ded5e88"),
    ("SB4", "smg-hd", "SMG2 HD Textures Full Size PNG.7z", "Super Mario Galaxy 2 HD · full size PNG", 1_285_810_478, "f8808e576eb7bf7eeb9b083c5bd212dc40de7622"),
    ("GKBEAF", "baten-kaitos-hd-texture-pack", "GKBEAF(English).zip", "Baten Kaitos HD", 1_466_110_572, "8c415072a2f5ab2f68aedea16004455d1256efd2"),
    ("GCCE01", "final-fantasy-crystal-chronicles-texture-pack-danke", "Final_Fantasy_Crystal_Chronicles_Texture_Pack_DDS_danke.zip",
        "Final Fantasy Crystal Chronicles HD · danke", 2_567_385_630, "8ef03bf14d9bac70d1664ac35f6ce8878dff0838"),
    ("GUP", "shadow-the-hedgehog-hd", "Shadow_the_Hedgehog_HD.zip", "Shadow the Hedgehog HD", 381_761_465, "aa05d8e098f49e1572c705ccaa34a39d9069b766"),
    ("GPN", "pn03-hd-texture-pack", "PN03-HD-Texture-Pack-GPN-v1.0.zip", "P.N.03 HD · v1.0", 1_515_190_372, "8e2c9fd1626acdd893292324972bf0a97567fa2d"),
    ("GGVP78", "spongebob-movie-game-upscaled-texture-pack", "Spongebob Movie Game Upscaled Texture Pack.rar",
        "The SpongeBob SquarePants Movie HD", 675_202_053, "81571513ae25091f3f7c5accd93fbb5e1537f80d"),
    ("GIHP78", "dolphin-scooby-doo-night-of-100-frights-hd-texture-pack", "Dolphin Scooby Doo Night of 100 Frights HD Texture Pack.rar",
        "Scooby-Doo! Night of 100 Frights HD", 603_899_232, "1e55e7f802bd0e5ad00538fb21d17a66417f723b"),
    ("RMKE01", "rmke-01", "RMKE01.rar", "Mario Sports Mix HD · 1vierock", 228_098_734, "97364bd96f36d5a02af87d72eae3dc9901101703"),
    ("RUFP99", "rufp-99", "RUFP99.rar", "Rune Factory Frontier HD · 1vierock", 566_352_000, "3be5fd28babbf74a764b0086e25dd57a51daeb70"),
    ("GMSP01", "gmsp-01-texture-pack_202202", "GMSP01 Texture Pack.zip", "Super Mario Sunshine HD", 1_590_448_666, "5f1207760c2a314cad6a5174bdbc1dc03d83777f"),
    ("RB4P08", "rb-4-p-08-texture-pack", "RB4P08 Texture Pack v2.zip", "Resident Evil 4 Wii Edition HD · v2", 876_875_837, "5c7c35e54df757fc5eb15b32e3b957a4da87b148"),
    ("RB4P08", "rb-4-p-08-texture-pack", "RB4P08 Texture Pack.zip", "Resident Evil 4 Wii Edition HD", 314_401_444, "9f5db9f1875d4d581d90ef8641ea49f0382d9341"),
    ("GCNE7D", "CNKGarupa-GC-TexturePack", "CNKGarupa-Beta-TexturePack.zip", "Crash Nitro Kart · Garupa Edition (beta)", 22_210_669, "d336eda112cfaf60cf6727b08fbbfcf12f512ffc"),
    ("SC2E8P", "conduit-2-hd-textures", "Conduit-2-HD-textures.zip", "Conduit 2 · texture restoration", 95_486_212, "388182b61a863cb06455551a3f6e38d186c05ccc"),
    ("SOME01", "SOME01", "SOM.7z", "Rhythm Heaven Fever HD", 76_520_841, "ae7ba2071dc18f8c9edc1966264d0670564256f8"),
    ("SSPE52", "sspe-52-hd-textures", "SSPE52 HD 2X.zip", "Skylanders: Spyro's Adventure HD · 2x", 6_551_724_874, "b825367a6c88cb7877e82086b31721b90839cadf"),
    // Henriko Magnifico's 4K packs (Andrea, 11 Dec): sizes and SHA-1 read from the archives the links serve.
    ("GZ2", "https://download.henrikomagnifico.dev/TP_4K", "ZTP 4K 4.0d (4K, Dolphin Edition).zip",
        "The Legend of Zelda: Twilight Princess 4K · 4.0d", 4_587_835_917, "1806faddd5d0dd791806ecba3ef7f555da1dccde"),
    ("GZL", "https://download.henrikomagnifico.dev/WW_4K", "ZWW4K 1.0.0d (4K).zip",
        "The Legend of Zelda: The Wind Waker 4K · 1.0.0d", 217_786_084, "2aaf88fee786b947bad0d2fc164ee7b03a9e2c4b"),
    ("SOU", "https://download.henrikomagnifico.dev/SS_4K", "Zelda Skyward Sword 4K (4K) 1.1.0.zip",
        "The Legend of Zelda: Skyward Sword 4K · 1.1.0", 1_408_879_043, "30e4b5a1f633f300323a5f6e0057be4ed43486b3"),
    ("GMS", "https://download.henrikomagnifico.dev/SMS_4K", "SMS 4K 2.0c (4K).zip",
        "Super Mario Sunshine 4K · 2.0c", 820_346_797, "fe7f41f91961ddc05895794c07f627234c1746b7"),
    ("GLM", "https://download.henrikomagnifico.dev/LUIGISMANSION_4K", "Luigi's Mansion 4K Texture Pack 1.1.0b (4K).zip",
        "Luigi's Mansion 4K · 1.1.0b", 1_784_484_160, "bb86a0f333886a478e81392e962a9b2a42f40db9"),
    ("GPV", "https://download.henrikomagnifico.dev/PIKMIN2_4K", "Pikmin 2 4K (4K) 1.5.0a.zip",
        "Pikmin 2 4K · 1.5.0a", 3_068_646_745, "0f260d025caaf0283e8f455d22689ac334520d19"),
    ("GPI", "https://download.henrikomagnifico.dev/PIKMIN1_4K", "Pikmin 4K 2.0a_1 (4K).zip",
        "Pikmin 4K · 2.0a_1", 1_240_690_969, "f1a0ee90bd7397c2c4d19eba38fd55f35b3bdcc8"),
];

/// Henriko Magnifico's 4K packs are served from his own site, not archive.org. Each archive also holds a
/// modified Dolphin, its runtime, shaders, settings and patch tools; only the folder named by the game's
/// key (`User/Load/Textures/GZ2`) is taken, as for every other pack.
pub(super) const DIRECT_HOST: &str = "download.henrikomagnifico.dev";

/// The download address of a pack whose item is a folder on `DIRECT_HOST`.
pub(super) fn direct_url(item: &str, file: &str) -> Option<reqwest::Url> {
    let folder = item.strip_prefix("https://")?.strip_prefix(DIRECT_HOST)?.strip_prefix('/')?;
    if folder.is_empty() || folder.contains(['/', '\\', '?', '#']) { return None; }
    let mut url = reqwest::Url::parse(&format!("https://{DIRECT_HOST}/")).ok()?;
    url.path_segments_mut().ok()?.pop_if_empty().push(folder).push(file);
    Some(url)
}

/// The catalogue as the list of packs by key, in the catalogue's order.
pub(super) fn index() -> Index {
    let mut packs = Index::new();
    for &(key, item, file, _, size, sha1) in CATALOG {
        packs.entry(key.to_owned()).or_default().push(Pack { name: file.to_owned(), size, sha1: sha1.to_owned(), item: Some(item.to_owned()) });
    }
    packs
}

/// What the player reads for one of the catalogue's files.
pub(super) fn label(file: &str) -> Option<&'static str> {
    CATALOG.iter().find(|entry| entry.2 == file).map(|entry| entry.3)
}

/// The folder a game's pack uses: its six-letter ID when a pack is made for that disc,
/// otherwise its first three letters, which Dolphin reads for every region of the game.
pub(super) fn key(id: &str) -> String {
    let id = id.trim().to_ascii_uppercase();
    if CATALOG.iter().any(|entry| entry.0 == id) { return id; }
    match id.get(..3) {
        Some(short) if CATALOG.iter().any(|entry| entry.0 == short) => short.to_owned(),
        _ => id,
    }
}

/// `User`, beside a portable Dolphin.
pub(super) fn user_root(binary: &Path) -> Option<PathBuf> {
    let beside = binary.parent()?;
    beside.join("portable.txt").is_file().then(|| beside.join("User"))
}

pub(super) fn textures(root: &Path) -> PathBuf { root.join("Load").join("Textures") }

/// Beside the game's folder, not inside it: Dolphin reads every file under the folder.
pub(super) fn marker(textures: &Path, key: &str) -> PathBuf { textures.join(format!(".aster-texture-pack-{key}.json")) }

fn gfx(root: &Path) -> PathBuf { root.join("Config").join("GFX.ini") }

fn read_gfx(path: &Path) -> io::Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && plain_path(path) => fs::read_to_string(path).map(Some),
        Ok(_) => Err(io::Error::other("Dolphin configuration is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn loading_on(root: &Path) -> bool {
    read_gfx(&gfx(root)).ok().flatten().is_some_and(|text| hires_textures_on(&text))
}

fn hires_textures_on(text: &str) -> bool {
    emulator_ini::value(text, "Settings", "HiresTextures")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
}

/// Turns on «Load custom textures». A Dolphin never opened yet has no GFX.ini: it is written with this one line.
pub(super) fn turn_on(root: &Path) -> bool {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = gfx(root);
    let Some(parent) = path.parent() else { return false; };
    if !super::ppsspp::safe_path(&path) { return false; }
    let Ok(before) = read_gfx(&path) else { return false; };
    if before.as_deref().is_some_and(hires_textures_on) { return true; }
    let mut text = before.clone().unwrap_or_default();
    if emulator_ini::set_or_add_windows(&mut text, "Settings", "HiresTextures", "True").is_none() { return false; }
    if fs::create_dir_all(parent).is_err() || !plain_path(parent) { return false; }
    let temporary = parent.join(format!(".gfx.aster-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let Ok(mut file) = fs::OpenOptions::new().write(true).create_new(true).open(&temporary) else { return false; };
    let written = file.write_all(text.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    if written.is_err() || !read_gfx(&path).is_ok_and(|current| current == before) || fs::rename(&temporary, &path).is_err() {
        let _ = fs::remove_file(temporary);
        return false;
    }
    true
}

fn holds_files(folder: &Path, depth: usize) -> bool {
    fs::read_dir(folder).is_ok_and(|entries| entries.flatten().any(|entry| {
        let path = entry.path();
        if path.is_file() { return true; }
        depth > 0 && path.is_dir() && plain_path(&path) && holds_files(&path, depth - 1)
    }))
}

/// The folder named exactly by the key, however deep the archive wraps it. Folders that only begin with
/// the key (`SC2E8P-desert`) are the pack's alternatives: Dolphin would load them together, so they stay out.
pub(super) fn folder_in(staging: &Path, key: &str, depth: usize) -> Option<PathBuf> {
    let entries: Vec<_> = fs::read_dir(staging).ok()?.flatten().map(|entry| entry.path()).filter(|path| path.is_dir() && plain_path(path)).collect();
    if let Some(found) = entries.iter().find(|path| path.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(key))) {
        if holds_files(found, 8) { return Some(found.clone()); }
    }
    if depth == 0 { return None; }
    entries.iter().find_map(|path| folder_in(path, key, depth - 1))
}

/// Something in the game's folder: Aster's pack when its marker is there, the player's own textures otherwise.
pub(super) fn filled(folder: &Path) -> bool { holds_files(folder, 8) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_is_whole_and_offers_the_lighter_galaxy_pack_first() {
        let packs = index();
        assert_eq!(packs.values().map(Vec::len).sum::<usize>(), CATALOG.len());
        for list in packs.values() {
            for pack in list {
                assert_eq!(pack.sha1.len(), 40);
                assert!(pack.sha1.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
                assert!(pack.size > 0 && pack.item.is_some() && label(&pack.name).is_some());
            }
        }
        assert_eq!(packs["RMG"][0].name, "SMG1 HD Textures 4x-1080p DDS.7z");
        assert_eq!(packs["RMG"].len(), 3);
    }

    #[test]
    fn the_4k_packs_come_from_their_own_site() {
        let url = direct_url("https://download.henrikomagnifico.dev/TP_4K", "ZTP 4K 4.0d (4K, Dolphin Edition).zip").unwrap();
        assert_eq!(url.as_str(), "https://download.henrikomagnifico.dev/TP_4K/ZTP%204K%204.0d%20(4K,%20Dolphin%20Edition).zip");
        assert!(direct_url("achd-v-25", "x.zip").is_none());
        assert!(direct_url("https://download.henrikomagnifico.dev/../x", "x.zip").is_none());
        assert!(direct_url("https://evil.example/TP_4K", "x.zip").is_none());
        for key in ["GZ2", "GZL", "SOU", "GMS", "GLM", "GPV", "GPI"] { assert!(index()[key][0].item.as_deref().is_some_and(|item| direct_url(item, "a.zip").is_some())); }
    }

    #[test]
    fn a_game_uses_its_full_id_or_the_three_letters_its_pack_is_made_for() {
        assert_eq!(key("GAFE01"), "GAF");
        assert_eq!(key("gafp01"), "GAF");
        assert_eq!(key("SC2E8P"), "SC2E8P");
        // A pack made for one region is not offered to another: the folder would not match its textures.
        assert_eq!(key("RB4E08"), "RB4E08");
        assert_eq!(key("GMSE01"), "GMS");
        assert_eq!(key("GZ2P01"), "GZ2");
        assert_eq!(key("ZZZE01"), "ZZZE01");
    }

    #[test]
    fn only_the_folder_named_by_the_key_is_taken() {
        let root = std::env::temp_dir().join(format!("aster-dolphin-textures-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for folder in ["wrap/SC2E8P-desert", "wrap/SC2E8P/sub", "empty/SOME01"] { fs::create_dir_all(root.join(folder)).unwrap(); }
        fs::write(root.join("wrap/SC2E8P-desert/tex1_a.png"), b"x").unwrap();
        fs::write(root.join("wrap/SC2E8P/sub/tex1_b.png"), b"x").unwrap();
        assert_eq!(folder_in(&root, "SC2E8P", 6), Some(root.join("wrap").join("SC2E8P")));
        // An empty folder of the right name is not a pack.
        assert_eq!(folder_in(&root, "SOME01", 6), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn loading_is_turned_on_in_a_new_or_existing_gfx_ini() {
        let root = std::env::temp_dir().join(format!("aster-dolphin-gfx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        assert!(!loading_on(&root));
        assert!(turn_on(&root));
        assert!(loading_on(&root));
        fs::write(gfx(&root), "[Settings]\r\nHiresTextures = False\r\nMSAA = 4\r\n").unwrap();
        assert!(turn_on(&root));
        let text = fs::read_to_string(gfx(&root)).unwrap();
        assert!(loading_on(&root) && text.contains("MSAA = 4"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_configuration_that_cannot_be_read_is_preserved() {
        let root = std::env::temp_dir().join(format!("aster-dolphin-gfx-unreadable-{}", std::process::id()));
        fs::create_dir_all(root.join("Config")).unwrap();
        let original = b"# comment\r\n\xff\r\n[Settings]\r\nMSAA = 4\r\n";
        fs::write(gfx(&root), original).unwrap();
        assert!(!turn_on(&root));
        assert_eq!(fs::read(gfx(&root)).unwrap(), original);
        let _ = fs::remove_dir_all(&root);
    }
}
