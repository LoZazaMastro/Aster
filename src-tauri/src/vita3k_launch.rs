use crate::emulators::rom_discovery;
use std::{fs, io::{Read, Write}, path::Path};

const SFO_LIMIT: u64 = 65_536;
const INVALID_GAME: &str = "The selected file is not a supported ROM";
const MISSING_GAME: &str = "This game is missing one or more files";
const WRONG_STORAGE: &str = "Choose the Vita3K executable configured for this game.";

pub(crate) struct Title {
    pub id: String,
    pub name: String,
}

fn sfo_title(reader: impl Read) -> Option<Title> {
    let mut bytes = Vec::new();
    reader.take(SFO_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > SFO_LIMIT { return None; }
    let text = |key| crate::emulators::ps3_text(&bytes, key);
    let id = text(b"TITLE_ID")?;
    if !crate::vita3k_trophies::valid_title(&id) || text(b"CATEGORY")?.as_str() != "gd" { return None; }
    let name = text(b"TITLE").map(|name| name.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|name| !name.is_empty()).unwrap_or_else(|| id.clone());
    Some(Title { id, name })
}

/// A Vita3K game is its own directory, within Vita3K's app tree.
pub(crate) fn installed(dir: &Path) -> Option<Title> {
    if !installed_layout(dir) { return None; }
    let title = extracted(dir)?;
    dir.file_name()?.eq_ignore_ascii_case(&title.id).then_some(title)
}

fn installed_layout(dir: &Path) -> bool {
    dir.parent().is_some_and(|app| app.file_name().is_some_and(|name| name.eq_ignore_ascii_case("app"))
        && app.parent().and_then(Path::file_name).is_some_and(|name| name.eq_ignore_ascii_case("ux0")))
}

pub(crate) fn extracted(dir: &Path) -> Option<Title> {
    let files = [dir.to_owned(), dir.join("sce_sys"), dir.join("sce_sys/param.sfo"), dir.join("eboot.bin")];
    if !files.iter().all(|path| rom_discovery::plain_path(path))
        || !fs::metadata(&files[3]).ok().is_some_and(|meta| meta.is_file() && meta.len() > 0) {
        return None;
    }
    sfo_title(fs::File::open(&files[2]).ok()?)
}

fn archive(path: &Path) -> Option<Title> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path).ok()?).ok()?;
    let mut sfo = None;
    let mut boot = false;
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).ok()?;
        let name = entry.name().ok()?;
        if entry.is_symlink() || entry.enclosed_name().is_none() || name.contains(['\\', ':']) { return None; }
        let lower_name = name.to_ascii_lowercase();
        if lower_name.contains("theme.xml") { return None; }
        if name == "sce_sys/param.sfo" {
            if sfo.replace(index).is_some() { return None; }
        } else if lower_name.contains("sce_sys/param.sfo") {
            // The upstream CLI installs all records it finds. Keep one base game per archive.
            return None;
        }
        if name.eq_ignore_ascii_case("eboot.bin") && !entry.is_dir() && entry.size() > 0 { boot = true; }
    }
    if !boot { return None; }
    let param = zip.by_index(sfo?).ok()?;
    sfo_title(param)
}

pub(crate) fn title(path: &Path) -> Option<Title> {
    if path.file_name()?.eq_ignore_ascii_case("eboot.bin") {
        let dir = path.parent()?;
        if installed_layout(dir) { installed(dir) } else { extracted(dir) }
    } else if path.extension()?.eq_ignore_ascii_case("vpk") {
        rom_discovery::plain_path(path).then(|| archive(path)).flatten()
    } else {
        None
    }
}

fn single_extracted_game(root: &Path) -> Option<()> {
    let param = root.join("sce_sys/param.sfo");
    let mut pending = vec![root.to_owned()];
    let mut count = 0;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            count += 1;
            let path = entry.path();
            if count > 100_000 || !rom_discovery::plain_path(&path) || path.file_name().is_some_and(|name|
                name.eq_ignore_ascii_case("theme.xml") || (name.eq_ignore_ascii_case("param.sfo") && path != param)) {
                return None;
            }
            if entry.file_type().ok()?.is_dir() { pending.push(path); }
        }
    }
    Some(())
}

pub(crate) fn installed_arguments(id: &str) -> Vec<String> {
    ["--frontend", "sdl", "-F", "--keep-config", "-r", id].map(str::to_owned).to_vec()
}

pub(crate) fn stored_title(args: &[String]) -> Option<&str> {
    let [frontend, sdl, fullscreen, keep_config, run, id] = args else { return None };
    (frontend == "--frontend" && sdl == "sdl" && fullscreen == "-F" && keep_config == "--keep-config"
        && run == "-r" && crate::vita3k_trophies::valid_title(id)).then_some(id.as_str())
}

pub(crate) fn launch(executable: &Path, rom: &Path, stored: Option<&str>) -> Result<Vec<String>, &'static str> {
    if !rom.is_absolute() || rom_discovery::network_rom_path(rom) { return Err(INVALID_GAME); }
    let storage = crate::vita3k_trophies::launch_storage(executable)?;
    let source = if rom.exists() { Some(title(rom).ok_or(INVALID_GAME)?) } else { None };
    let id = source.as_ref().map(|title| title.id.as_str()).or(stored).ok_or(MISSING_GAME)?;
    if stored.is_some_and(|saved| saved != id) { return Err(INVALID_GAME); }

    let app_root = storage.join("ux0/app");
    for folder in [&storage, &storage.join("ux0"), &app_root] {
        match fs::symlink_metadata(folder) {
            Ok(meta) if !meta.is_dir() || !rom_discovery::plain_path(folder) => return Err(WRONG_STORAGE),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(WRONG_STORAGE),
            _ => {}
        }
    }
    let target = app_root.join(id);
    let extracted = rom.file_name().is_some_and(|name| name.eq_ignore_ascii_case("eboot.bin")).then(|| rom.parent()).flatten();
    if extracted.is_some_and(installed_layout) && source.is_some() {
        let selected = rom.parent().and_then(|path| path.canonicalize().ok()).ok_or(MISSING_GAME)?;
        if Some(selected) != target.canonicalize().ok() { return Err(WRONG_STORAGE); }
    }

    match fs::symlink_metadata(&target) {
        Ok(_) => return if installed(&target).is_some() { Ok(installed_arguments(id)) } else { Err(MISSING_GAME) },
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(WRONG_STORAGE),
        Err(_) => {}
    }
    if source.is_none() { return Err(MISSING_GAME); }
    let installer_input = match extracted {
        Some(dir) if !installed_layout(dir) => {
            single_extracted_game(dir).ok_or(INVALID_GAME)?;
            dir
        }
        None if rom.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("vpk")) => rom,
        _ => return Err(MISSING_GAME),
    };
    let mut args = ["--frontend", "sdl", "-F", "--keep-config"].map(str::to_owned).to_vec();
    args.push(crate::library::real_path(&installer_input.to_string_lossy()));
    Ok(args)
}

pub(crate) fn stored_game_installed(executable: &Path, args: &[String]) -> bool {
    if !executable.file_name().is_some_and(|name| name.eq_ignore_ascii_case("Vita3K.exe")) || !executable.is_file() {
        return false;
    }
    stored_title(args).zip(crate::vita3k_trophies::app_directory(executable))
        .and_then(|(id, root)| installed(&root.join(id))).is_some()
}

pub(crate) fn use_default_config(executable: &Path, args: &mut Vec<String>) -> Result<(), &'static str> {
    let parent = executable.parent().ok_or(WRONG_STORAGE)?;
    let portable = parent.join("portable");
    let config = (if portable.is_dir() { &portable } else { parent }).join("config.yml");
    let storage = crate::vita3k_trophies::launch_storage(executable)?;
    match fs::OpenOptions::new().write(true).create_new(true).open(&config) {
        Ok(mut file) => {
            let path = crate::library::real_path(&storage.to_string_lossy());
            let yaml_value = serde_json::to_string(&path).map_err(|_| WRONG_STORAGE)?;
            writeln!(file, "pref-path: {yaml_value}").map_err(|_| "Could not save changes")?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("Could not save changes"),
    }
    if !rom_discovery::plain_path(&config) || !config.is_file() { return Err(WRONG_STORAGE); }
    // Vita3K validates -r in the default storage, then merges the selected YAML into the session.
    args.splice(0..0, ["-c".to_owned(), crate::library::real_path(&config.to_string_lossy())]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("aster-vita-{}-{}", std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn sfo(id: &str, category: &str) -> Vec<u8> {
        let fields = [("TITLE_ID", id), ("CATEGORY", category), ("TITLE", "Test game")];
        let mut entries = Vec::new();
        let mut keys = Vec::new();
        let mut values = Vec::new();
        for (key, value) in fields {
            entries.extend((keys.len() as u16).to_le_bytes());
            entries.extend(0x0204u16.to_le_bytes());
            entries.extend(((value.len() + 1) as u32).to_le_bytes());
            entries.extend(((value.len() + 1) as u32).to_le_bytes());
            entries.extend((values.len() as u32).to_le_bytes());
            keys.extend(key.bytes().chain([0]));
            values.extend(value.bytes().chain([0]));
        }
        let key_base = 20 + entries.len() as u32;
        let mut result = b"\0PSF\x01\x01\0\0".to_vec();
        result.extend(key_base.to_le_bytes());
        result.extend((key_base + keys.len() as u32).to_le_bytes());
        result.extend(3u32.to_le_bytes());
        result.extend(entries);
        result.extend(keys);
        result.extend(values);
        result
    }

    fn make_app(root: &Path, id: &str) -> PathBuf {
        let dir = root.join("ux0/app").join(id);
        fs::create_dir_all(dir.join("sce_sys")).unwrap();
        fs::write(dir.join("sce_sys/param.sfo"), sfo(id, "gd")).unwrap();
        let boot = dir.join("eboot.bin");
        fs::write(&boot, b"dummy boot file").unwrap();
        boot
    }

    #[test]
    fn vita_vpk_is_only_used_until_the_matching_app_exists() {
        let root = Fixture::new();
        let exe = root.0.join("Vita3K.exe");
        fs::create_dir(root.0.join("portable")).unwrap();
        let archive = root.0.join("My game.vpk");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("sce_sys/param.sfo", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&sfo("PCSA00001", "gd")).unwrap();
        zip.start_file("eboot.bin", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"dummy boot file").unwrap();
        zip.finish().unwrap();
        assert_eq!(launch(&exe, &archive, None).unwrap()[..4], ["--frontend", "sdl", "-F", "--keep-config"]);
        assert!(launch(&exe, &archive, None).unwrap().last().unwrap().ends_with("My game.vpk"));
        let target = root.0.join("portable/fs/ux0/app/PCSA00001");
        fs::create_dir_all(&target).unwrap();
        assert!(launch(&exe, &archive, None).is_err());
        let boot = make_app(&root.0.join("portable/fs"), "PCSA00001");
        let installed = installed_arguments("PCSA00001");
        assert_eq!(launch(&exe, &archive, None).unwrap(), installed);
        assert_eq!(launch(&exe, &boot, None).unwrap(), installed);
        fs::remove_file(&archive).unwrap();
        assert_eq!(launch(&exe, &archive, stored_title(&installed)).unwrap(), installed);
    }

    #[test]
    fn vita_app_discovery_uses_the_installed_boot_file() {
        let root = Fixture::new();
        let boot = make_app(&root.0, "PCSA00001");
        let scan = rom_discovery::scan_catalog_root(&root.0, None, None, &false.into(), &mut |_, _| {});
        assert_eq!(scan.games.len(), 1);
        assert!(scan.games[0].path().ends_with("eboot.bin"));
        let elsewhere = make_app(&root.0.join("other storage"), "PCSA00001");
        fs::create_dir(root.0.join("portable")).unwrap();
        make_app(&root.0.join("portable/fs"), "PCSA00001");
        assert!(launch(&root.0.join("Vita3K.exe"), &elsewhere, None).is_err());
        fs::write(boot.parent().unwrap().join("sce_sys/param.sfo"), sfo("PCSA00002", "gd")).unwrap();
        assert!(title(&boot).is_none());
    }

    #[test]
    fn emudeck_scan_reads_roms_and_only_the_two_installed_game_folders() {
        let fixture = Fixture::new();
        let root = fixture.0.join("Emulation");
        for folder in ["roms", "bios", "saves", "tools", "storage/other"] {
            let folder = root.join(folder).join("ps2");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("Example.iso"), b"fixture").unwrap();
        }
        let ps3 = root.join("storage/rpcs3/dev_hdd0/game/BLUS00001");
        fs::create_dir_all(ps3.join("USRDIR")).unwrap();
        fs::write(ps3.join("PARAM.SFO"), sfo("BLUS00001", "HG")).unwrap();
        fs::write(ps3.join("USRDIR/EBOOT.BIN"), b"fixture").unwrap();
        let vita = make_app(&root.join("storage/Vita3K"), "PCSA00001");
        let roots: Vec<_> = rom_discovery::rom_search_roots(&root).collect();
        assert_eq!(roots.len(), 3);
        let paths: Vec<_> = roots.iter().flat_map(|source| {
            rom_discovery::scan_catalog_root(source, None, None, &false.into(), &mut |_, _| {}).games
        }).map(|game| game.path().replace('\\', "/").to_ascii_lowercase()).collect();
        assert_eq!(paths.len(), 3, "{paths:?}");
        assert!(paths.iter().any(|path| path.ends_with("emulation/roms/ps2/example.iso")));
        assert!(paths.iter().any(|path| path.ends_with("dev_hdd0/game/blus00001/usrdir/eboot.bin")));
        assert!(paths.iter().any(|path| path.ends_with("vita3k/ux0/app/pcsa00001/eboot.bin")));
        assert!(rom_discovery::inspect_file(vita.to_str().unwrap(), Some("vita")).is_ok());
        assert!(rom_discovery::rom_search_root(&root.join("storage/other")).is_none());
    }
}
