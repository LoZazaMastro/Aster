//! The name an emulator gives a pad, learnt from the emulator itself (Andrea, 23 Dec: «le cose che ci sono
//! adesso, anche con eventuali aggiornamenti degli emulatori, funzionerebbero»).
//!
//! RPCS3 and Dolphin find a pad by its name. Aster writes the name its own SDL reads, and both sides agree
//! today. An update of the emulator can change the name it reads for the same pad, and the pad would be gone
//! with nothing on screen to say why. Both emulators write the pads they see in their own log: before each
//! launch Aster reads what the last run saw, and where the emulator named a pad differently, its name is the
//! one written from then on. Nothing is learnt unless the answer is certain: one pad Aster named that the
//! emulator did not see, and one name the emulator saw that Aster did not write.
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};

const RECORD: &str = ".aster-pad-names.json";
/// The pads are listed when the emulator starts: the first part of a run's log is enough.
const READ: u64 = 4 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize, PartialEq, Clone)]
struct Record {
    /// The names Aster wrote at the last launch, as its own SDL reads them.
    #[serde(default)] written: Vec<String>,
    /// When that launch was, in seconds: a log older than this is not that run's.
    #[serde(default)] at: u64,
    /// Where the log ended at that launch, for an emulator that adds to its log.
    #[serde(default)] offset: u64,
    /// Aster's name → the emulator's, where they differ.
    #[serde(default)] names: HashMap<String, String>,
}

/// An emulator's log: written again at each run, or added to.
pub(crate) enum Log<'a> { Whole(&'a Path), Added(&'a Path) }

fn distinct(names: Vec<&String>) -> Vec<&String> {
    let mut out: Vec<&String> = Vec::new();
    for name in names { if !out.contains(&name) { out.push(name); } }
    out
}

/// What one more run teaches. True when a name was learnt or forgotten.
fn learn(names: &mut HashMap<String, String>, written: &[String], seen: &[String]) -> bool {
    if written.is_empty() || seen.is_empty() { return false; }
    let before = names.clone();
    // The emulator reads the pad as Aster does again: its other name is over.
    names.retain(|aster, _| !(written.contains(aster) && seen.contains(aster)));
    let mut left: Vec<&String> = seen.iter().collect();
    let mut missed = Vec::new();
    for name in written {
        let expected = names.get(name).unwrap_or(name);
        match left.iter().position(|seen| *seen == expected) {
            Some(at) => { left.remove(at); }
            None => missed.push(name),
        }
    }
    if let ([aster], [emulator]) = (distinct(missed).as_slice(), distinct(left).as_slice()) {
        names.insert((*aster).clone(), (*emulator).clone());
    }
    *names != before
}

fn read_log(log: &Log, record: &Record) -> Option<String> {
    let (path, added) = match log { Log::Whole(path) => (*path, false), Log::Added(path) => (*path, true) };
    let data = fs::metadata(path).ok()?;
    let written = data.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    if written < record.at { return None; }
    let mut file = fs::File::open(path).ok()?;
    if added && data.len() >= record.offset { file.seek(SeekFrom::Start(record.offset)).ok()?; }
    let mut bytes = Vec::new();
    file.take(READ).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The connected pads' names as this emulator reads them. `folder` keeps what was learnt, beside the
/// emulator's own settings; `seen` reads the pads out of the emulator's log.
pub(crate) fn as_seen(folder: &Path, emulator: &str, log: Log, connected: &[String], seen: fn(&str) -> Vec<String>) -> Vec<String> {
    let file = folder.join(RECORD);
    let stored: Record = fs::read_to_string(&file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let mut record = stored.clone();
    if record.at > 0 {
        if let Some(text) = read_log(&log, &record) {
            let before = record.names.clone();
            if learn(&mut record.names, &record.written, &seen(&text)) {
                for (aster, theirs) in &record.names {
                    if before.get(aster) != Some(theirs) {
                        crate::log::info(&format!("{emulator} pads: it reads «{aster}» as «{theirs}», its name is written from now on"));
                    }
                }
                for aster in before.keys().filter(|aster| !record.names.contains_key(*aster)) {
                    crate::log::info(&format!("{emulator} pads: it reads «{aster}» under that name again"));
                }
            }
        }
    }
    record.written = connected.to_vec();
    record.at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs());
    record.offset = match log { Log::Added(path) => fs::metadata(path).map_or(0, |data| data.len()), Log::Whole(_) => 0 };
    if record != stored && crate::emulators::rom_discovery::plain_path(folder) {
        let saved = fs::create_dir_all(folder).ok()
            .and_then(|()| serde_json::to_string(&record).ok())
            .is_some_and(|text| fs::write(&file, text).is_ok());
        if !saved { crate::log::warn(&format!("{emulator} pads: could not keep the names it reads")); }
    }
    connected.iter().map(|name| record.names.get(name).unwrap_or(name).clone()).collect()
}

/// RPCS3's log: «SDL: Found game pad 1: type=6, real_type=6, name='DualSense Wireless Controller', guid='…».
pub(crate) fn rpcs3_seen(log: &str) -> Vec<String> {
    let mut pads: Vec<(&str, String)> = Vec::new();
    for line in log.lines() {
        let Some((_, rest)) = line.split_once("SDL: Found game pad ") else { continue };
        let Some((id, rest)) = rest.split_once(':') else { continue };
        let Some(name) = rest.split_once("name='").and_then(|(_, rest)| rest.split_once("', guid='")).map(|(name, _)| name) else { continue };
        if !pads.iter().any(|(known, _)| *known == id) { pads.push((id, name.to_owned())); }
    }
    pads.into_iter().map(|(_, name)| name).collect()
}

/// Dolphin's log: «Added device: SDL/0/DualSense Wireless Controller».
pub(crate) fn dolphin_seen(log: &str) -> Vec<String> {
    let mut devices: Vec<&str> = Vec::new();
    for line in log.lines() {
        let Some((_, device)) = line.split_once("Added device: SDL/") else { continue };
        let device = device.trim_end();
        if !devices.contains(&device) { devices.push(device); }
    }
    devices.into_iter().filter_map(|device| device.split_once('/').map(|(_, name)| name.to_owned())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> { list.iter().map(|name| (*name).to_owned()).collect() }

    #[test]
    fn a_name_is_learnt_only_when_the_answer_is_certain() {
        let mut known = HashMap::new();
        // Same name on both sides: nothing to learn.
        assert!(!learn(&mut known, &names(&["DualSense Wireless Controller"]), &names(&["DualSense Wireless Controller"])));
        // The emulator saw no pad, or its log says nothing: nothing to learn.
        assert!(!learn(&mut known, &names(&["DualSense Wireless Controller"]), &[]));
        // One pad written, one other name seen (twice: it reconnected): that is its name there.
        assert!(learn(&mut known, &names(&["DualSense Wireless Controller", "Xbox Series X Controller"]),
            &names(&["Xbox Series X Controller", "PS5 Controller", "PS5 Controller"])));
        assert_eq!(known.get("DualSense Wireless Controller").map(String::as_str), Some("PS5 Controller"));
        // Learnt: the next run is in agreement.
        assert!(!learn(&mut known, &names(&["DualSense Wireless Controller"]), &names(&["PS5 Controller"])));
        // Two pads unseen and two unknown names: no guess.
        let mut unsure = HashMap::new();
        assert!(!learn(&mut unsure, &names(&["A", "B"]), &names(&["C", "D"])));
        assert!(!learn(&mut unsure, &names(&["A"]), &names(&["C", "D"])));
        // The emulator goes back to Aster's name: the other one is forgotten.
        assert!(learn(&mut known, &names(&["DualSense Wireless Controller"]), &names(&["DualSense Wireless Controller"])));
        assert!(known.is_empty());
    }

    #[test]
    fn the_pads_are_read_out_of_each_emulators_log() {
        let rpcs3 = "·! 0:00:15.49 {Pad Thread} SDL: Using version: 3.4.22\n\
            ·! 0:00:15.51 {Pad Thread} SDL: Found game pad 1: type=6, real_type=6, name='DualSense Wireless Controller', guid='05', path='x'\n\
            ·! 0:00:15.52 {Pad Thread} SDL: Found game pad 1: type=6, real_type=6, name='DualSense Wireless Controller', guid='05', path='x'\n\
            ·! 0:00:15.53 {Pad Thread} SDL: Found game pad 2: type=1, real_type=1, name='Player's Pad', guid='03', path='y'\n";
        assert_eq!(rpcs3_seen(rpcs3), names(&["DualSense Wireless Controller", "Player's Pad"]));
        let dolphin = "00:01:234 ControllerInterface.cpp:300 N[CI]: Added device: DInput/0/Keyboard Mouse\r\n\
            00:01:240 ControllerInterface.cpp:300 N[CI]: Added device: SDL/0/DualSense Wireless Controller\r\n\
            00:01:250 ControllerInterface.cpp:300 N[CI]: Added device: XInput/0/Gamepad\r\n\
            00:02:000 ControllerInterface.cpp:300 N[CI]: Added device: SDL/0/DualSense Wireless Controller\r\n\
            00:02:001 ControllerInterface.cpp:300 N[CI]: Added device: SDL/1/DualSense Wireless Controller\r\n";
        assert_eq!(dolphin_seen(dolphin), names(&["DualSense Wireless Controller", "DualSense Wireless Controller"]));
    }
}
