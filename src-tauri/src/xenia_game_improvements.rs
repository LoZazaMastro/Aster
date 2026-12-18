//! A Xenia patch is tied to the hash of the executable loaded by Canary,
//! including a title update. Capture that hash from the managed run.
use sha1::{Digest, Sha1};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

const LOG_PREFIX_LIMIT: u64 = 8 * 1024 * 1024;
static RUN: AtomicU64 = AtomicU64::new(0);

fn plain(path: &Path) -> bool {
    path.is_absolute() && path.ancestors().take_while(|path| path.has_root())
        .all(crate::emulators::rom_discovery::plain_path)
}

fn file_destination(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) => metadata.is_file() && plain(path),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound
            && path.parent().is_some_and(plain),
    }
}

fn identity_path(root: &Path, binary: &Path, rom: &Path) -> Option<PathBuf> {
    let mut stamp = Sha1::new();
    for path in [binary, rom] {
        let canonical = path.canonicalize().ok()?;
        if !plain(&canonical) { return None; }
        let metadata = canonical.metadata().ok()?;
        if !metadata.is_file() { return None; }
        let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        stamp.update(canonical.as_os_str().as_encoded_bytes());
        stamp.update([0]);
        stamp.update(metadata.len().to_le_bytes());
        stamp.update(modified.as_nanos().to_le_bytes());
    }
    let location = root.join(".aster-xenia-identities").join(format!("{:x}.txt", stamp.finalize()));
    plain(root).then_some(location)
}

fn expected_module(rom: &Path) -> Option<String> {
    if rom.extension()?.eq_ignore_ascii_case("xex") {
        return Some(rom.file_name()?.to_str()?.to_ascii_lowercase());
    }
    Some("default.xex".into())
}

fn hex<T>(text: &str, width: usize, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    (text.len() == width && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| parse(text)).flatten()
}

fn capture_entries(log: impl BufRead, module: &str) -> Option<(u32, u64)> {
    let mut found = None;
    let mut matching = false;
    let mut hash = None;
    let mut size = 0;
    for line in log.lines() {
        let line = line.ok()?;
        if let Some((_, name)) = line.split_once("Module ").filter(|(prefix, name)| {
            name.ends_with(':') && (prefix.trim().is_empty() || prefix.trim_start().starts_with("i>"))
        }) {
            matching = name.trim_end_matches(':').rsplit(['\\', '/', ':'])
                .next().is_some_and(|name| name.eq_ignore_ascii_case(module));
            hash = None;
            size = 0;
        }
        if !matching { continue; }
        size += 1;
        if size > 200 { matching = false; continue; }
        if let Some(value) = line.trim().strip_prefix("Module Hash: ") {
            hash = hex(value, 16, |value| u64::from_str_radix(value, 16).ok())
                .filter(|value| !matches!(*value, 0 | u64::MAX));
        }
        if let Some(value) = line.trim().strip_prefix("Title ID: ") {
            let title = hex(value, 8, |value| u32::from_str_radix(value, 16).ok()).filter(|value| *value != 0);
            if let Some(pair) = title.zip(hash) {
                if found.is_some_and(|before| before != pair) { return None; }
                found = Some(pair);
            }
            matching = false;
        }
    }
    found
}

pub(crate) fn identity(root: &Path, binary: &Path, rom: &Path) -> Option<(u32, u64)> {
    let path = identity_path(root, binary, rom)?;
    if !plain(&path) || path.metadata().ok()?.len() > 32 { return None; }
    let text = fs::read_to_string(path).ok()?;
    let (title, hash) = text.trim().split_once(' ')?;
    Some((hex(title, 8, |value| u32::from_str_radix(value, 16).ok())?,
        hex(hash, 16, |value| u64::from_str_radix(value, 16).ok())?))
}

pub(crate) fn prepare(root: &Path, binary: &Path, rom: &Path, args: &mut Vec<String>) -> Option<crate::emulators::VideoCleanup> {
    if args.iter().take_while(|arg| arg.as_str() != "--").any(|arg| matches!(arg.split('=').next(), Some("--log_file" | "--launch_module"))) {
        return None;
    }
    let stamp = identity_path(root, binary, rom)?;
    let module = expected_module(rom)?;
    let directory = stamp.parent()?;
    if let Err(error) = fs::create_dir(directory) {
        if error.kind() != std::io::ErrorKind::AlreadyExists { return None; }
    }
    if !plain(directory) || !directory.is_dir() { return None; }
    let run = RUN.fetch_add(1, Ordering::Relaxed);
    let log = directory.join(format!("run-{}-{run}.log", std::process::id()));
    let argument = log.to_str()?;
    fs::OpenOptions::new().write(true).create_new(true).open(&log).ok()?;
    args.insert(0, format!("--log_file={argument}"));
    Some(Box::new(move || {
        let result = observe(&log, &stamp, &module);
        let last = log.with_file_name("last-run.log");
        if plain(&log) && file_destination(&last) {
            let _ = crate::emulator_bios::publish_file(&log, &last, true);
        }
        if let Some((title, hash)) = result {
            crate::log::info(&format!("Xenia: verified patch identity title={title:08X} executable={hash:016X}"));
        }
    }))
}

fn observe(log: &Path, stamp: &Path, module: &str) -> Option<(u32, u64)> {
    const ERROR: &str = "Could not read the Xenia patch identity";
    use std::io::Read;
    if !plain(log) || !file_destination(stamp) { return None; }
    let mut log = BufReader::new(fs::File::open(log).ok()?.take(LOG_PREFIX_LIMIT));
    let expected_root = stamp.parent()?.parent()?.canonicalize().ok()?;
    if effective_storage_root(&mut log)? != expected_root { return None; }
    let (title, hash) = capture_entries(log, module)?;
    let previous = crate::emulator_bios::read_firmware_config(stamp, ERROR).ok()?;
    crate::emulator_bios::write_emulator_config(stamp, previous.as_deref(), &format!("{title:08X} {hash:016X}\n"), ERROR).ok()?;
    Some((title, hash))
}

fn effective_storage_root(log: &mut impl BufRead) -> Option<PathBuf> {
    let mut root = None;
    // Canary loads the config between these startup messages. Its configured root may
    // override the first root it prints and select a different catalog.
    for line in log.lines().take(1024) {
        let line = line.ok()?;
        if let Some((_, value)) = line.split_once("Storage root: ")
            .or_else(|| line.split_once("Storage root from config: ")) {
            root = Some(Path::new(value.trim()).canonicalize().ok()?);
        }
        if line.contains("Content root: ") { return root; }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_update_is_identified_from_the_default_module_and_other_modules_are_ignored() {
        let text = b"i> 00000001 Module game:\\default.xex:\r\nModule Hash: 1234567890ABCDEF\r\n    XEX_HEADER_EXECUTION_INFO:\r\n       Title ID: 12345678\r\ni> 00000001 Module game:\\another.xex:\nModule Hash: 0123456789ABCDEF\n       Title ID: 23456789\n";
        assert_eq!(capture_entries(text.as_slice(), "default.xex"), Some((0x12345678, 0x1234567890abcdef)));
        assert!(capture_entries(text.as_slice(), "third.xex").is_none());
    }

    #[test]
    fn first_managed_run_records_exact_identity_and_rejects_another_storage_root() {
        let nonce = RUN.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("aster-xenia-test-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let binary = root.join("xenia_canary.exe");
        let rom = root.join("title.iso");
        fs::write(&binary, b"xenia test").unwrap();
        fs::write(&rom, b"title test").unwrap();

        assert_eq!(identity(&root, &binary, &rom), None);
        let mut args = Vec::new();
        let cleanup = prepare(&root, &binary, &rom, &mut args).unwrap();
        let log = Path::new(args[0].strip_prefix("--log_file=").unwrap());
        let prelude = "i> loading config\n".repeat(320);
        let module = "i> 00000001 Module game:\\default.xex:\nModule Hash: 1234567890ABCDEF\n       Title ID: 12345678\n";
        fs::write(log, format!("i> Storage root: {}\n{prelude}i> Content root: {}\n{module}", root.display(), root.display())).unwrap();
        cleanup();
        assert_eq!(identity(&root, &binary, &rom), Some((0x12345678, 0x1234567890abcdef)));
        assert!(log.with_file_name("last-run.log").is_file());
        assert!(!log.exists());

        let other_rom = root.join("other.iso");
        fs::write(&other_rom, b"other title").unwrap();
        let mut args = Vec::new();
        let cleanup = prepare(&root, &binary, &other_rom, &mut args).unwrap();
        let log = Path::new(args[0].strip_prefix("--log_file=").unwrap());
        fs::write(log, format!("i> Storage root: {}\n{prelude}i> Storage root from config: {}\ni> Content root: {}\n{module}",
            root.display(), root.parent().unwrap().display(), root.display())).unwrap();
        cleanup();
        assert_eq!(identity(&root, &binary, &other_rom), None);
        assert!(log.with_file_name("last-run.log").is_file());
        assert!(!log.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ambiguous_default_modules_are_rejected() {
        let text = b"Module game:\\default.xex:\nModule Hash: 1234567890ABCDEF\nTitle ID: 12345678\nModule game:\\default.xex:\nModule Hash: 0234567890ABCDEF\nTitle ID: 12345678\n";
        assert!(capture_entries(text.as_slice(), "default.xex").is_none());
    }
}
