//! A Dolphin bundle can also contain a complete emulator. Read only the chosen
//! game's textures, without passing unrelated filenames through Windows tar.
use super::{
    free_space, plain_path,
    texture_rar::{create_dirs, inside},
    CANCELLED, UNREADABLE,
};
use std::{
    fs,
    io::{Read, Seek, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) fn extract(archive: &Path, staging: &Path, serial: &str, stop: &AtomicBool) -> Result<(), &'static str> {
    if !plain_path(staging) || !matches!(serial.len(), 3 | 6) || !serial.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(UNREADABLE);
    }
    // Cache names end in .rar even for a ZIP. Check the contents before trusting any paths.
    let mut file = fs::File::open(archive).map_err(|_| UNREADABLE)?;
    let mut signature = [0; 4];
    file.read_exact(&mut signature).map_err(|_| UNREADABLE)?;
    if &signature != b"PK\x03\x04" {
        return Err(UNREADABLE);
    }
    file.rewind().map_err(|_| UNREADABLE)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| UNREADABLE)?;
    if zip.offset() != 0 || zip.has_duplicate_names() {
        return Err(UNREADABLE);
    }

    let mut chosen = Vec::new();
    let mut bundled = false;
    for index in 0..zip.len() {
        if stop.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        let entry = zip.by_index_raw(index).map_err(|_| UNREADABLE)?;
        let name = entry.name().map_err(|_| UNREADABLE)?.replace('\\', "/");
        let parts: Vec<_> = name.split('/').collect();
        let Some(pos) = parts.iter().position(|p| p.eq_ignore_ascii_case(serial)) else {
            continue;
        };
        if entry.is_symlink() || inside(&name).is_none() {
            return Err(UNREADABLE);
        }
        if entry.is_dir() {
            continue;
        }
        let full = pos >= 3
            && parts[pos - 3..pos]
                .iter()
                .zip(["User", "Load", "Textures"])
                .all(|(part, expected)| part.eq_ignore_ascii_case(expected));
        if bundled && !full {
            continue;
        }
        if pos > 6 || parts.len() <= pos + 1 {
            continue;
        }
        let relative = inside(&parts[pos..].join("/")).ok_or(UNREADABLE)?;
        let ext = relative
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let image = matches!(ext.as_str(), "png" | "dds");
        if !image && !matches!(ext.as_str(), "json" | "txt") {
            continue;
        }
        if !entry.is_file()
            || entry.encrypted()
            || entry
                .unix_mode()
                .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
        {
            return Err(UNREADABLE);
        }
        // Some standalone packs have just <ID>/..., others bundle User/Load/Textures/<ID>.
        if full && !bundled {
            chosen.clear();
            bundled = true;
        }
        chosen.push((index, parts[..pos].join("/"), relative, image && entry.size() > 0));
    }
    let root = &chosen.first().ok_or(UNREADABLE)?.1;
    if chosen.iter().any(|e| &e.1 != root) || !chosen.iter().any(|e| e.3) {
        return Err(UNREADABLE);
    }

    let mut budget = free_space(staging).unwrap_or(u64::MAX);
    let mut buffer = vec![0; 256 * 1024];
    for (index, _, relative, _) in chosen {
        if stop.load(Ordering::Acquire) {
            return Err(CANCELLED);
        }
        let mut entry = zip.by_index(index).map_err(|_| UNREADABLE)?;
        let mut remaining = entry.size();
        budget = budget
            .checked_sub(remaining)
            .ok_or("Not enough free space for this Texture Pack")?;
        create_dirs(staging, relative.parent().ok_or(UNREADABLE)?)?;
        let mut out = fs::File::create_new(staging.join(relative)).map_err(|_| UNREADABLE)?;
        loop {
            if stop.load(Ordering::Acquire) {
                return Err(CANCELLED);
            }
            let n = entry.read(&mut buffer).map_err(|_| UNREADABLE)?;
            if n == 0 {
                break;
            }
            remaining = remaining.checked_sub(n as u64).ok_or(UNREADABLE)?;
            out.write_all(&buffer[..n]).map_err(|_| UNREADABLE)?;
        }
        if remaining != 0 {
            return Err(UNREADABLE);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{write::SimpleFileOptions, ZipWriter};

    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture(names: &[&str], link: bool) -> Fixture {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("aster-dolphin-zip-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let f = Fixture(root);
        fs::create_dir(f.0.join("stage")).unwrap();
        let mut writer = ZipWriter::new(fs::File::create_new(f.0.join("pack.rar")).unwrap());
        for name in names {
            writer
                .start_file(
                    *name,
                    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
                )
                .unwrap();
            writer.write_all(b"sample").unwrap();
        }
        if link {
            writer
                .add_symlink("ABC/link.dds", "../other", SimpleFileOptions::default())
                .unwrap();
        }
        writer.finish().unwrap();
        f
    }

    fn run(f: &Fixture, serial: &str, cancel: bool) -> Result<(), &'static str> {
        extract(
            &f.0.join("pack.rar"),
            &f.0.join("stage"),
            serial,
            &AtomicBool::new(cancel),
        )
    }

    #[test]
    fn bundle_keeps_only_the_requested_game_and_no_programs() {
        let f = fixture(
            &[
                "bundle/一Read me一",
                "bundle/program.exe",
                "ABC/other.dds",
                "bundle/User/Load/Textures/ABC/水/day.dds",
                "bundle/User/Load/Textures/ABC/info.json",
                "bundle/User/Load/Textures/ABC/program.exe",
                "bundle/User/Load/Textures/XYZ/night.png",
            ],
            false,
        );
        run(&f, "ABC", false).unwrap();
        let stage = f.0.join("stage");
        assert_eq!(fs::read_dir(&stage).unwrap().count(), 1);
        assert_eq!(fs::read_dir(stage.join("ABC")).unwrap().count(), 2);
        assert_eq!(fs::read(stage.join("ABC/水/day.dds")).unwrap(), b"sample");
        assert!(stage.join("ABC/info.json").is_file());
    }

    #[test]
    fn standalone_six_letter_id_and_cancellation() {
        let f = fixture(&["wrap/ABC001/test.PNG"], false);
        assert_eq!(run(&f, "ABC001", true), Err(CANCELLED));
        assert_eq!(run(&f, "ABC", false), Err(UNREADABLE));
        run(&f, "ABC001", false).unwrap();
        assert!(f.0.join("stage/ABC001/test.PNG").is_file());
    }

    #[test]
    fn refuses_unsafe_or_ambiguous_destinations_before_writing() {
        for name in [
            "ABC/../../outside.dds",
            r"ABC\..\outside.dds",
            "/ABC/bad.png",
            "ABC/NUL.png",
            "ABC/image:stream.dds",
            "other/ABC/b.png",
            "ABC/end./a.png",
        ] {
            let f = fixture(&["ABC/ok.dds", name], false);
            assert_eq!(run(&f, "ABC", false), Err(UNREADABLE), "{name}");
            assert_eq!(fs::read_dir(f.0.join("stage")).unwrap().count(), 0);
        }
        let f = fixture(&["ABC/ok.dds"], true);
        assert_eq!(run(&f, "ABC", false), Err(UNREADABLE));
        assert_eq!(fs::read_dir(f.0.join("stage")).unwrap().count(), 0);
    }

    #[test]
    fn refuses_non_zip_and_does_not_overwrite_existing_files() {
        let f = fixture(&["ABC/ok.dds"], false);
        fs::create_dir(f.0.join("stage/ABC")).unwrap();
        let original = f.0.join("stage/ABC/ok.dds");
        fs::write(&original, b"old").unwrap();
        assert_eq!(run(&f, "ABC", false), Err(UNREADABLE));
        assert_eq!(fs::read(original).unwrap(), b"old");
        fs::write(f.0.join("pack.rar"), b"Rar!").unwrap();
        assert_eq!(run(&f, "ABC", false), Err(UNREADABLE));
    }
}
