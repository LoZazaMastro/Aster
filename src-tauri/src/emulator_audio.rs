use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use super::{managed_binary_running, managed_emulator, managed_emulator_root, pcsx2_video, Profile, VideoCleanup};
use crate::emulator_bios::{read_firmware_config, write_emulator_config};
use crate::store::Settings;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AudioLayout {
    Stereo,
    Surround51,
    Surround71,
}

use AudioLayout::{Stereo, Surround51, Surround71};
const TWO: &[AudioLayout] = &[Stereo, Surround51];
const THREE: &[AudioLayout] = &[Stereo, Surround51, Surround71];
const PROFILE_ERROR: &str = "Could not apply the emulator audio format";
const SETUP_ERROR: &str = "Could not prepare the emulator settings";
const ACTIVE_SESSION: &str = "Close the emulator before starting another game";
static FILE_LAUNCH: Mutex<()> = Mutex::new(());

pub(super) fn selected(settings: &Settings, profile: &Profile) -> Option<AudioLayout> {
    let aster = settings.aster.as_ref()?;
    let entry = aster.get("emulatorProfiles")?.as_array()?.iter()
        .find(|value| value.get("id").and_then(serde_json::Value::as_str) == Some(profile.id.as_str()));
    match entry.and_then(|value| value.get("audioLayoutOverride")) {
        Some(value) => AudioLayout::deserialize(value).ok(),
        None => AudioLayout::deserialize(aster.get("emulation")?.get("audioLayout")?).ok(),
    }
}

pub(super) fn supported(profile: &Profile) -> &'static [AudioLayout] {
    let binary = Path::new(&profile.executable);
    let supplied = || profile.arguments.iter().map(String::as_str).take_while(|arg| *arg != "--");
    match profile.preset.as_str() {
        "pcsx2" if pcsx2_video::managed(binary).is_some() && !pcsx2_video::native_configuration(supplied()) => THREE,
        "dolphin" if managed_emulator(binary, "dolphin", "Dolphin.exe", "portable.txt")
            && !super::dolphin_uses_explicit_profile(supplied()) => TWO,
        "cemu" if file_profile(binary, FileFormat::Cemu).is_some() => TWO,
        // xbased mixes stereo or 5.1 (its `audio` option), set on the command line at each launch.
        "xbased" if super::xbased_setup::managed(binary).is_some() && !super::xbased_setup::own_configuration(supplied()) => TWO,
        "rpcs3" if file_profile(binary, FileFormat::Rpcs3).is_some() && !explicit_rpcs3(supplied()) => THREE,
        _ => &[],
    }
}

/// The layout the emulator will use: the chosen one when it supports it, and 5.1 for a 7.1 choice
/// on an emulator that stops at 5.1 (Dolphin's Pro Logic II decoder), so surround never falls back to stereo.
pub(super) fn closest(profile: &Profile, layout: AudioLayout) -> Option<AudioLayout> {
    let supported = supported(profile);
    if supported.contains(&layout) { Some(layout) }
    else if layout == Surround71 && supported.contains(&Surround51) { Some(Surround51) }
    else { None }
}

fn explicit_rpcs3<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    args.any(|arg| arg == "--config" || arg.starts_with("--config="))
}

pub(super) fn dolphin_args(args: &mut Vec<String>, layout: AudioLayout) {
    if layout == Surround71 { return; }
    let end = args.iter().position(|arg| arg == "--").unwrap_or(args.len());
    let supplied = &args[..end];
    let mut native_decoder = false;
    let mut native_dsp = false;
    let mut native_backend = false;
    for (index, arg) in supplied.iter().enumerate() {
        let value = match arg.as_str() {
            "-C" | "--config" => supplied.get(index + 1).map(String::as_str),
            "-a" | "--audio_emulation" => { native_dsp = true; None }
            _ => {
                native_dsp |= arg.starts_with("--audio_emulation=") || arg.starts_with("-a") && !arg.starts_with("--");
                arg.strip_prefix("--config=").or_else(|| arg.strip_prefix("-C"))
            }
        };
        if let Some((key, value)) = value.and_then(|value| value.split_once('=')) {
            native_decoder |= key.eq_ignore_ascii_case("Dolphin.Core.DPL2Decoder");
            native_dsp |= key.eq_ignore_ascii_case("Dolphin.Core.DSPHLE");
            native_backend |= key.eq_ignore_ascii_case("Dolphin.DSP.Backend")
                && !["Cubeb", "OpenAL", "Pulse"].iter().any(|backend| value.eq_ignore_ascii_case(backend));
        }
    }
    if native_decoder || layout == Surround51 && (native_dsp || native_backend) { return; }
    let values = if layout == Surround51 {
        &["--config", "Dolphin.Core.DPL2Decoder=True", "--config", "Dolphin.Core.DSPHLE=False"][..]
    } else {
        &["--config", "Dolphin.Core.DPL2Decoder=False"][..]
    };
    args.splice(end..end, values.iter().map(|value| (*value).to_owned()));
}

#[derive(Clone, Copy)]
enum FileFormat { Cemu, Rpcs3 }

struct AudioFile {
    configuration: PathBuf,
    journal: PathBuf,
    format: FileFormat,
}

fn file_profile(binary: &Path, format: FileFormat) -> Option<AudioFile> {
    let (preset, name, relative) = match format {
        FileFormat::Cemu => ("cemu", "Cemu.exe", "portable/settings.xml"),
        FileFormat::Rpcs3 => ("rpcs3", "rpcs3.exe", "portable/config/config.yml"),
    };
    let root = managed_emulator_root(binary, preset, name)?;
    let portable = root.join("portable");
    if !portable.is_dir() || !portable.ancestors().all(super::rom_discovery::plain_path) {
        return None;
    }
    Some(AudioFile {
        configuration: root.join(relative),
        journal: portable.join(".aster-audio-session.json"),
        format,
    })
}

pub(super) const CEMU_DEFAULT: &str = "<content><check_update>false</check_update><Graphic><api>1</api></Graphic><Audio><TVChannels>1</TVChannels></Audio></content>\n";

fn initialize_cemu(configuration: &Path) -> Result<(), &'static str> {
    // Cemu opens Getting Started when the portable settings file is absent.
    // Keep its first-run Vulkan and stereo defaults, and let Aster manage updates.
    if read_firmware_config(configuration, SETUP_ERROR)?.is_none() {
        write_emulator_config(
            configuration, None,
            CEMU_DEFAULT,
            SETUP_ERROR,
        )?;
    }
    Ok(())
}

fn xml_audio(text: &str) -> Option<Range<usize>> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let audio = doc.root_element().children().find(|node| node.has_tag_name("Audio"))?;
    let mut channels = audio.children().filter(|node| node.has_tag_name("TVChannels"));
    let node = channels.next()?.first_child()?;
    if channels.next().is_some() || !node.is_text() || node.next_sibling().is_some() { return None; }
    let range = node.range();
    let value = text.get(range.clone())?;
    if value.trim().is_empty() { return None; }
    let start = range.start + value.len() - value.trim_start().len();
    Some(start..start + value.trim().len())
}

fn yaml_audio(text: &str) -> Option<Range<usize>> {
    let mut in_audio = false;
    let mut offset = 0;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        let line_content = line.trim_end();
        let heading = if offset == 0 { line_content.trim_start_matches('\u{feff}') } else { line_content };
        if !heading.trim().is_empty() && !heading.starts_with(' ') && !heading.starts_with('#') {
            in_audio = heading == "Audio:";
        }
        if let Some(value) = in_audio.then(|| line_content.strip_prefix("  Audio Format:")).flatten() {
            let content = value.split_once(" #").map_or(value, |(value, _)| value).trim();
            if found.is_some() || content.is_empty() { return None; }
            let start = offset + line_content.len() - value.trim_start().len();
            found = Some(start..start + content.len());
        }
        offset += line.len();
    }
    found
}

impl AudioFile {
    fn field(&self, text: &str) -> Option<Range<usize>> {
        match self.format { FileFormat::Cemu => xml_audio(text), FileFormat::Rpcs3 => yaml_audio(text) }
    }

    fn value(&self, layout: AudioLayout) -> Option<&'static str> {
        Some(match (self.format, layout) {
            (FileFormat::Cemu, Stereo) => "1",
            (FileFormat::Cemu, Surround51) => "2",
            (FileFormat::Cemu, Surround71) => return None,
            (FileFormat::Rpcs3, Stereo) => "Stereo",
            (FileFormat::Rpcs3, Surround51) => "Surround 5.1",
            (FileFormat::Rpcs3, Surround71) => "Surround 7.1",
        })
    }

    fn normalized_value<'a>(&self, value: &'a str) -> &'a str {
        match self.format {
            FileFormat::Cemu => value,
            FileFormat::Rpcs3 => value.strip_prefix('"').and_then(|value| value.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|value| value.strip_suffix('\'')))
                .unwrap_or(value),
        }
    }

    fn native_value(&self, value: &str) -> bool {
        match self.format {
            FileFormat::Cemu => matches!(value, "0" | "1" | "2"),
            FileFormat::Rpcs3 => matches!(self.normalized_value(value), "Stereo" | "Surround 5.1" | "Surround 7.1" | "Automatic"),
        }
    }

    fn read(path: &Path) -> Result<Option<String>, &'static str> {
        if !path.ancestors().skip(1).all(super::rom_discovery::plain_path) { return Err(PROFILE_ERROR); }
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() && super::rom_discovery::plain_path(path) => {
                read_firmware_config(path, PROFILE_ERROR)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(PROFILE_ERROR),
        }
    }

    fn restore(&self) -> Result<(), &'static str> {
        let Some(saved) = Self::read(&self.journal)? else { return Ok(()); };
        let journal: Journal = serde_json::from_str(&saved).map_err(|_| PROFILE_ERROR)?;
        if ![Stereo, Surround51, Surround71].into_iter().any(|layout| self.value(layout) == Some(journal.applied.as_str()))
            || !self.native_value(&journal.before) { return Err(PROFILE_ERROR); }
        if let Some(original) = Self::read(&self.configuration)? {
            if let Some(field) = self.field(&original)
                .filter(|field| self.normalized_value(&original[field.clone()]) == journal.applied) {
                let mut next = original.clone();
                next.replace_range(field, &journal.before);
                write_emulator_config(&self.configuration, Some(&original), &next, PROFILE_ERROR)?;
            }
        }
        fs::remove_file(&self.journal).map_err(|_| PROFILE_ERROR)
    }

    fn apply(&self, layout: AudioLayout) -> Result<bool, &'static str> {
        let (Some(value), Some(original)) = (self.value(layout), Self::read(&self.configuration)?) else { return Ok(false); };
        let Some(field) = self.field(&original) else { return Ok(false); };
        let current = &original[field.clone()];
        if self.normalized_value(current) == value || !self.native_value(current) { return Ok(false); }
        let saved = serde_json::to_string(&Journal { before: original[field.clone()].to_owned(), applied: value.to_owned() })
            .map_err(|_| PROFILE_ERROR)?;
        let mut next = original.clone();
        next.replace_range(field, value);
        write_emulator_config(&self.journal, None, &saved, PROFILE_ERROR)?;
        write_emulator_config(&self.configuration, Some(&original), &next, PROFILE_ERROR)?;
        Ok(true)
    }
}

#[derive(Deserialize, Serialize)]
struct Journal {
    before: String,
    applied: String,
}

pub(super) fn prepare_file(binary: &Path, preset: &str, args: &[String], layout: Option<AudioLayout>, native_language: bool)
    -> Result<(Option<MutexGuard<'static, ()>>, Option<VideoCleanup>), &'static str>
{
    let format = match preset { "cemu" => FileFormat::Cemu, "rpcs3" => FileFormat::Rpcs3, _ => return Ok((None, None)) };
    let Some(file) = file_profile(binary, format) else { return Ok((None, None)); };
    let guard = FILE_LAUNCH.lock().map_err(|_| PROFILE_ERROR)?;
    if managed_binary_running(binary).map_err(|_| PROFILE_ERROR)? {
        return match fs::symlink_metadata(&file.journal) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((Some(guard), None)),
            _ => Err(ACTIVE_SESSION),
        };
    }
    if let Err(error) = file.restore() {
        crate::log::warn(error);
        return Ok((Some(guard), None));
    }
    if matches!(format, FileFormat::Cemu) {
        initialize_cemu(&file.configuration)?;
        if let Some(portable) = file.configuration.parent() {
            let sdl3 = binary.parent().zip(binary.file_name().and_then(|name| name.to_str()))
                .is_some_and(|(folder, program)| super::emulator_motion::uses_sdl3(folder, program));
            if sdl3 { crate::log::info("cemu: built with SDL 3, pads named its way"); }
            if let Err(error) = super::emulator_motion::prepare_cemu(portable, sdl3) {
                crate::log::warn(error);
            }
        }
    }
    if !native_language && (preset == "cemu" || !explicit_rpcs3(args.iter().map(String::as_str).take_while(|arg| *arg != "--"))) {
        if let Err(error) = super::emulator_language::console_config(preset, &file.configuration) {
            crate::log::warn(error);
        }
    }
    let Some(layout) = layout.filter(|_| preset != "rpcs3" || !explicit_rpcs3(args.iter().map(String::as_str).take_while(|arg| *arg != "--"))) else {
        return Ok((Some(guard), None));
    };
    let changed = match file.apply(layout) {
        Ok(changed) => changed,
        Err(error) => {
            crate::log::warn(error);
            file.restore()?;
            false
        }
    };
    let cleanup = changed.then(|| {
        let binary = binary.to_owned();
        Box::new(move || {
            if let Ok(_guard) = FILE_LAUNCH.lock() {
                if matches!(managed_binary_running(&binary), Ok(false)) {
                    if let Err(error) = file.restore() { crate::log::warn(error); }
                }
            }
        }) as VideoCleanup
    });
    Ok((Some(guard), cleanup))
}

pub(crate) fn prepare_setup(binary: &Path) -> Result<Option<MutexGuard<'static, ()>>, &'static str> {
    for preset in ["cemu", "rpcs3"] {
        let (guard, _) = prepare_file(binary, preset, &[], None, false)?;
        if guard.is_some() { return Ok(guard); }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_only_familiar_audio_fields() {
        let cemu = "<content><Audio><TVVolume>50</TVVolume><TVChannels> 1 </TVChannels><PadChannels>1</PadChannels></Audio></content>";
        assert_eq!(&cemu[xml_audio(cemu).unwrap()], "1");
        let rpcs3 = "\u{feff}Core:\r\n  PPU Decoder: Recompiler\r\nAudio:\r\n  Audio Format: Surround 5.1 # keep\r\n  Audio Channel Layout: Automatic\r\n";
        assert_eq!(&rpcs3[yaml_audio(rpcs3).unwrap()], "Surround 5.1");
        let changed = "\u{feff}Audio:\r\n  Audio Format: Manual\r\n";
        assert_eq!(&changed[yaml_audio(changed).unwrap()], "Manual");
        assert!(yaml_audio("Audio:\n  Audio Format: Stereo\n  Audio Format: Automatic\n").is_none());
    }

    #[test]
    fn dolphin_audio_is_inserted_before_content_and_keeps_native_dsp() {
        let mut normal = vec!["--batch".to_owned(), "--".to_owned(), "game.iso".to_owned()];
        dolphin_args(&mut normal, Surround51);
        assert_eq!(&normal[1..5], ["--config", "Dolphin.Core.DPL2Decoder=True", "--config", "Dolphin.Core.DSPHLE=False"]);
        let mut explicit = vec!["--audio_emulation=HLE".to_owned()];
        dolphin_args(&mut explicit, Surround51);
        assert_eq!(explicit, ["--audio_emulation=HLE"]);
    }
}
