//! Eden Qt 0.2.1 reads confirmStop only from the global UI group. The
//! command line and per-game INI cannot override it. Scope a temporary
//! pair to a direct game launch in an existing external portable folder.
use super::{eden_game_improvements, emulator_ini, managed_binary_running, rom_discovery, VideoCleanup};
use crate::emulator_bios::{read_firmware_config, write_emulator_config};
use std::fs;
use std::path::Path;

const FILE: &str = "qt-config.ini";
const JOURNAL: &str = ".aster-eden-exit-session";
const ERROR: &str = "Eden: could not safely update the temporary exit setting";
const MODE: &str = "confirmStop";
const DEFAULT: &str = "confirmStop\\default";
const NEVER: (&str, &str) = ("2", "false");

// Accept only complete, unambiguous pairs in the format Eden itself
// writes. Do not repair a partial, malformed or newer configuration.
fn settings(text: &str) -> Option<(&str, &str)> {
    let get = |key| {
        let value = emulator_ini::optional_exact_value(text, "UI", key)??;
        (emulator_ini::optional_windows_value(text, "UI", key)?? == value).then_some(value)
    };
    let pair = (get(MODE)?, get(DEFAULT)?);
    matches!(pair, ("0" | "1" | "2", "true" | "false")).then_some(pair)
}

fn replace(current: &str, values: (&str, &str)) -> Result<String, &'static str> {
    let mut next = current.to_owned();
    for (key, value) in [(MODE, values.0), (DEFAULT, values.1)] {
        emulator_ini::set_or_add(&mut next, "UI", key, value).ok_or(ERROR)?;
    }
    if settings(&next) != Some(values) { return Err(ERROR); }
    Ok(next)
}

fn check(directory: &Path) -> Result<(), &'static str> {
    if !directory.ancestors().all(rom_discovery::plain_path) { return Err(ERROR); }
    for name in [FILE, JOURNAL] {
        let path = directory.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && rom_discovery::plain_path(&path) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(ERROR),
        }
    }
    Ok(())
}

fn restore(directory: &Path) -> Result<(), &'static str> {
    check(directory)?;
    let journal = directory.join(JOURNAL);
    let Some(saved) = read_firmware_config(&journal, ERROR)? else { return Ok(()) };
    let before = saved.strip_prefix("aster-eden-v1:").and_then(|s| s.split_once(':')).ok_or(ERROR)?;
    if before == NEVER || !matches!(before, ("0" | "1" | "2", "true" | "false")) { return Err(ERROR); }
    let file = directory.join(FILE);
    if let Some(current) = read_firmware_config(&file, ERROR)? {
        // Eden rewrites unrelated settings on exit. Merge into that latest
        // text, and respect even a partial change to the user's exit choice.
        if settings(&current) == Some(NEVER) {
            let next = replace(&current, before)?;
            write_emulator_config(&file, Some(&current), &next, ERROR)?;
        }
    }
    if read_firmware_config(&journal, ERROR)? != Some(saved) { return Err(ERROR); }
    fs::remove_file(journal).map_err(|_| ERROR)
}

fn apply(directory: &Path) -> Result<bool, &'static str> {
    // Also recover a launch interrupted before its exit observer finished.
    restore(directory)?;
    let file = directory.join(FILE);
    let Some(current) = read_firmware_config(&file, ERROR)? else { return Ok(false) };
    let Some(before) = settings(&current) else { return Ok(false) };
    if before == NEVER { return Ok(false); }
    let next = replace(&current, NEVER)?;
    let saved = format!("aster-eden-v1:{}:{}", before.0, before.1);
    write_emulator_config(&directory.join(JOURNAL), None, &saved, ERROR)?;
    if let Err(error) = write_emulator_config(&file, Some(&current), &next, ERROR) {
        // Publication can have succeeded before read-back failed.
        restore(directory)?;
        return Err(error);
    }
    Ok(true)
}

pub(super) fn prepare(binary: &Path) -> Result<Option<VideoCleanup>, &'static str> {
    if !binary.is_absolute() || rom_discovery::network_rom_path(binary)
        || !rom_discovery::plain_path(binary) { return Ok(None); }
    let directory = binary.parent().ok_or(ERROR)?.join("user/config");
    if !directory.is_dir() || !managed_binary_running(binary).is_ok_and(|running| !running)
        || !apply(&directory)? { return Ok(None); }
    let binary = binary.to_owned();
    Ok(Some(Box::new(move || {
        // The launcher releases the launch lock on failed spawn and runs
        // the same cleanup after the child exits on success.
        let Ok(_guard) = eden_game_improvements::LAUNCH.lock() else { return };
        if managed_binary_running(&binary).is_ok_and(|running| !running) {
            if let Err(error) = restore(&directory) { crate::log::warn(error); }
        }
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "\u{feff}[UI]\r\nconfirmStop\\default=true\r\nconfirmStop=0\r\nfullscreen=false\r\n[Controls]\r\nplayer_0=custom\r\n";

    fn fixture(name: &str, run: impl FnOnce(&Path)) {
        let path = std::env::temp_dir().join(format!("aster-eden-exit-{name}-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&path).unwrap();
        run(&path);
        assert!(!path.join(JOURNAL).exists());
        fs::remove_file(path.join(FILE)).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn failed_launch_restores_the_original_pair_and_removes_the_journal() {
        fixture("failed", |dir| {
            let path = dir.join(FILE);
            assert!(!apply(dir).unwrap());
            assert!(!path.exists());
            fs::write(&path, INI).unwrap();
            assert!(apply(dir).unwrap());
            assert_eq!(settings(&fs::read_to_string(&path).unwrap()), Some(NEVER));
            restore(dir).unwrap();
            restore(dir).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), INI);
        });
    }

    #[test]
    fn recover_interrupted_session_and_preserve_changes_made_by_eden() {
        fixture("interrupted", |dir| {
            let path = dir.join(FILE);
            fs::write(&path, INI).unwrap();
            assert!(apply(dir).unwrap());
            let actual = fs::read_to_string(&path).unwrap().replace("fullscreen=false", "fullscreen=true");
            fs::write(&path, actual).unwrap();
            assert!(apply(dir).unwrap());
            restore(dir).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), INI.replace("fullscreen=false", "fullscreen=true"));
        });
    }

    #[test]
    fn never_overwrite_a_change_to_either_exit_key_or_recreate_a_deleted_file() {
        fixture("concurrent", |dir| {
            let path = dir.join(FILE);
            for (key, selected) in [(MODE, "1"), (DEFAULT, "true")] {
                fs::write(&path, INI).unwrap();
                assert!(apply(dir).unwrap());
                let mut changed = fs::read_to_string(&path).unwrap();
                emulator_ini::set_or_add(&mut changed, "UI", key, selected).unwrap();
                fs::write(&path, &changed).unwrap();
                restore(dir).unwrap();
                assert_eq!(fs::read_to_string(&path).unwrap(), changed);
            }
            fs::write(&path, INI).unwrap();
            assert!(apply(dir).unwrap());
            fs::remove_file(&path).unwrap();
            restore(dir).unwrap();
            assert!(!path.exists());
            fs::write(&path, INI).unwrap();
        });
    }

    #[test]
    fn partial_duplicate_custom_or_unrecognized_settings_are_untouched() {
        fixture("skip", |dir| {
            let path = dir.join(FILE);
            for text in [INI.replace("=0", "=3"), INI.replace("=true", "=invalid"),
                INI.replace("confirmStop=0", "confirmStop=0\r\nconfirmStop=1"),
                INI.replace("confirmStop=0", "confirmStop=0\r\nConfirmStop=1"),
                INI.replace("confirmStop=0", ""), INI.replace("[UI]", "[UI]\n[UI]"),
                replace(INI, NEVER).unwrap()] {
                fs::write(&path, &text).unwrap();
                assert!(!apply(dir).unwrap());
                assert_eq!(fs::read_to_string(&path).unwrap(), text);
                assert!(!dir.join(JOURNAL).exists());
            }
            let journal = dir.join(JOURNAL);
            fs::write(&journal, "unrelated").unwrap();
            assert!(apply(dir).is_err());
            assert_eq!(fs::read_to_string(&journal).unwrap(), "unrelated");
            fs::remove_file(journal).unwrap();
        });
    }
}
