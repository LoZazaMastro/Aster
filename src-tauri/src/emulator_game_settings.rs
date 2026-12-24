//! The settings a single game keeps for itself, over the emulator's own.
//! Andrea, 14 Dec: «Per ogni gioco emulato… una nuova tab… Emulazione… Ogni impostazione in questa pagina si
//! applica solo a questo gioco»; 21 Dec: the same «per tutti gli emulatori disponibili».
//!
//! The emulator's global configuration is never written here. Each emulator gets the choices the way it reads
//! them:
//! - `Native`: a small file per game the emulator lays over the global one (PCSX2, DuckStation, Dolphin, Azahar,
//!   Eden, Cemu, xbased);
//! - `Derived`: RPCS3's custom configuration, rebuilt by `rpcs3_database::apply` before each launch;
//! - `Kept`: the choices stay in Aster's own folder and reach the emulator at launch, on its command line or in a
//!   file made from them. A per-game file the player made in the emulator would win over those, so a setting
//!   already written there is changed in that file.
//!
//! melonDS is left out: it has no settings per game, reads its configuration from one fixed place and its command
//! line only takes the ROM and fullscreen. To add an emulator: say in `placed` which of its settings apply to one
//! game, in `game_config` what identifies the game, and in `arguments` how the choices reach the launch.
use std::collections::BTreeSet;
use super::*;
use crate::emulators::{emulation_textures, ensure_emulator_flag, ppsspp_video};

const GAME_UNAVAILABLE: &str = "This game cannot have its own emulator settings";
const GAME_OWN_CONFIG: &str = "This game already has a custom configuration made in RPCS3";
const VITA_MARK: &str = "<!-- Aster: this game's own settings, rebuilt before each launch. Saving them in Vita3K makes the file yours. -->";

/// Vita3K's per-game file replaces every section it contains, so a section is always written whole:
/// section, attribute, key in config.yml, Vita3K's default.
const VITA: [(&str, &str, &str, &str); 29] = [
    ("gpu", "backend-renderer", "backend-renderer", "Vulkan"),
    ("gpu", "gpu-idx", "gpu-idx", "0"),
    ("gpu", "high-accuracy", "high-accuracy", "false"),
    ("gpu", "resolution-multiplier", "resolution-multiplier", "1"),
    ("gpu", "disable-surface-sync", "disable-surface-sync", "true"),
    ("gpu", "screen-filter", "screen-filter", "Bilinear"),
    ("gpu", "memory-mapping", "memory-mapping", "double-buffer"),
    ("gpu", "v-sync", "v-sync", "true"),
    ("gpu", "anisotropic-filtering", "anisotropic-filtering", "1"),
    ("gpu", "async-pipeline-compilation", "async-pipeline-compilation", "true"),
    ("gpu", "import-textures", "import-textures", "false"),
    ("gpu", "export-textures", "export-textures", "false"),
    ("gpu", "export-as-png", "export-as-png", "true"),
    ("gpu", "vblank-rate", "vblank-rate", "60"),
    ("gpu", "shader-cache", "shader-cache", "true"),
    ("gpu", "spirv-shader", "spirv-shader", "false"),
    ("gpu", "texture-cache", "texture-cache", "true"),
    ("audio", "audio-backend", "audio-backend", "SDL"),
    ("audio", "audio-volume", "audio-volume", "100"),
    ("audio", "enable-ngs", "ngs-enable", "true"),
    ("system", "pstv-mode", "pstv-mode", "false"),
    ("system", "sys-button", "sys-button", "1"),
    ("system", "sys-lang", "sys-lang", "1"),
    ("system", "sys-date-format", "sys-date-format", "2"),
    ("system", "sys-time-format", "sys-time-format", "0"),
    ("emulator", "file-loading-delay", "file-loading-delay", "0"),
    ("emulator", "stretch-the-display-area", "stretch_the_display_area", "false"),
    ("emulator", "fullscreen-hd-res-pixel-perfect", "fullscreen_hd_res_pixel_perfect", "false"),
    ("system", "ime-langs", "ime-langs", "4"),
];

#[derive(Deserialize, Serialize, Default)]
struct GameChoice {
    section: String,
    key: String,
    raw: String,
    /// What the emulator's per-game file held before the choice, put back when the choice is removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<String>,
    /// The same for the keys Qt emulators write beside a value (`\use_global`, `\default`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    beside: BTreeMap<String, Option<String>>,
}

#[derive(Deserialize, Serialize, Default)]
struct GameChoices {
    values: BTreeMap<String, GameChoice>,
    /// Aster made the emulator's per-game file: it goes away again when nothing of the player's is left in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    created: bool,
}

/// A per-game file the player may have made inside the emulator.
enum Own {
    None,
    /// PPSSPP and Mednafen: one file in the format of the global one.
    File(PathBuf),
    RetroArch { folder: PathBuf, library: String, directory: String, content: String },
    Vita { file: PathBuf, global: PathBuf },
}

enum Place {
    /// `base`: what the emulator reads for this game while the file does not exist (Cemu's bundled profile).
    Native { file: PathBuf, base: Option<PathBuf> },
    Derived { file: PathBuf },
    Kept { file: PathBuf, own: Own },
}

struct GameConfig { place: Place, preset: String, root: PathBuf, core: Option<String>, id: String }

/// The game a page or a launch is about.
pub(in crate::emulators) struct Subject<'a> {
    pub(in crate::emulators) profile: &'a Profile,
    pub(in crate::emulators) binary: &'a Path,
    pub(in crate::emulators) rom: &'a Path,
    /// The Vita title saved with the game, for a package removed after its installation.
    pub(in crate::emulators) vita_title: Option<&'a str>,
}

/// Where Aster keeps the choices for the emulators that have no file per game of their own.
pub(in crate::emulators) fn kept_folder() -> PathBuf { crate::paths::get().data().join("emulation").join("games") }

/// The section and key a setting has for one game, when the emulator can apply it to a single game.
fn placed(row: &Definition) -> Option<(String, String)> {
    if row.folder { return None; }
    let same = || Some((row.section.clone(), row.key.clone()));
    match (row.preset.as_str(), row.file.as_str(), row.section.as_str(), row.key.as_str()) {
        // PCSX2 removes these two from a game's file: there they are patches the player turns on one by one.
        ("pcsx2", _, _, "EnableWideScreenPatches" | "EnableNoInterlacingPatches") => None,
        ("pcsx2", _, "EmuCore/GS" | "EmuCore" | "Framerate" | "SPU2/Output", _) => same(),
        ("duckstation", _, "GPU" | "Display" | "Main" | "Audio" | "Console" | "BIOS", _) => same(),
        ("dolphin", "User/Config/Dolphin.ini", "Core" | "DSP", _) => same(),
        ("dolphin", "User/Config/GFX.ini", section, key) => Some((format!("Video_{section}"), key.to_owned())),
        ("rpcs3", "portable/config/config.yml", _, _) => same(),
        // Azahar and Eden read these from the global file only.
        ("azahar", _, "UI", _) | ("azahar", _, _, "output_type" | "init_clock") | ("eden", _, "UI", _) => None,
        ("azahar" | "eden", _, _, _) => same(),
        ("cemu", _, "Graphic", "api") => Some(("Graphics".into(), "graphics_api".into())),
        ("cemu", _, _, _) => row.game.then(same).flatten(),
        // Controllers, shortcuts, menus, the network and the hard disk belong to the whole console.
        ("xbased", _, _, "pointer" | "net" | "hdde") => None,
        ("xbased", _, _, key) if ["pad.", "kind.", "hkpad.", "ui."].iter().any(|start| key.starts_with(start)) => None,
        // The flags of `video` are settings of their own in a game's file.
        ("xbased", _, _, "video#10000") => Some((String::new(), "widescreen".into())),
        ("xbased", _, _, "video#80000") => Some((String::new(), "p480".into())),
        ("xbased", _, _, "video#20000") => Some((String::new(), "p720".into())),
        ("xbased", _, _, "video#40000") => Some((String::new(), "i1080".into())),
        ("xbased", _, _, _) => same(),
        ("vita3k", _, _, key) => VITA.iter().find(|entry| entry.2 == key).map(|entry| (entry.0.to_owned(), entry.1.to_owned())),
        ("retroarch" | "ppsspp" | "flycast" | "xenia" | "mame" | "mednafen" | "mgba" | "mesen" | "snes9x" | "mupen64plus", _, _, _) => same(),
        _ => None,
    }
}

fn safe_target(path: &Path) -> bool {
    path.ancestors().skip(1).filter(|folder| folder.exists()).all(rom_discovery::plain_path)
        && match fs::symlink_metadata(path) {
            Ok(meta) => meta.is_file() && rom_discovery::plain_path(path),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
}

fn name(path: Option<&std::ffi::OsStr>) -> Result<String, &'static str> {
    path.and_then(|name| name.to_str()).filter(|name| !name.is_empty() && !name.contains(['/', '\\', ':'])).map(str::to_owned).ok_or(GAME_UNAVAILABLE)
}

/// RetroArch's core for this profile (`-L cores/snes9x_libretro.dll`), named as in the settings catalog.
fn retroarch_core(arguments: &[String]) -> Option<String> {
    let at = arguments.iter().position(|arg| arg == "-L" || arg == "--libretro")?;
    Path::new(arguments.get(at + 1)?).file_stem()?.to_str().map(str::to_ascii_lowercase)
}

/// The folder RetroArch gives a core under `config`, which is the core's own name for itself.
fn retroarch_library(core: &str) -> Option<&'static str> {
    definitions().iter().find(|row| row.core.as_deref() == Some(core))?.file.split('/').nth(1)
}

fn mednafen_own(root: &Path, stem: &str) -> Own {
    // `pgconfig/<game>.<system>.cfg`. Two systems for one name cannot be told apart from here.
    let start = format!("{stem}.");
    let mut files = fs::read_dir(root.join("pgconfig")).into_iter().flatten().flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        name.strip_prefix(&start)?.strip_suffix(".cfg").filter(|system| !system.is_empty() && !system.contains('.'))?;
        Some(entry.path())
    });
    match (files.next(), files.next()) {
        (Some(file), None) => Own::File(file),
        _ => Own::None,
    }
}

fn game_config(subject: &Subject, root: &Path, kept: &Path) -> Result<GameConfig, &'static str> {
    let Subject { profile, binary, rom, vita_title } = *subject;
    let folder = |file: &str| -> Result<PathBuf, &'static str> {
        let text = read_firmware_config(&root.join(file), READ_ERROR)?.unwrap_or_default();
        let name = emulator_ini::value(&text, "Folders", "GameSettings").map(str::trim).filter(|name| !name.is_empty())
            .unwrap_or("gamesettings").to_owned();
        Ok(root.join(name))
    };
    let native = |file: PathBuf| Place::Native { file, base: None };
    // The name a game goes by where nothing better identifies it. The extension keeps two consoles apart.
    let named = || name(rom.file_name());
    let keep = |id: &str, own: Own| Place::Kept { file: kept.join(&profile.preset).join(format!("{id}.json")), own };
    let mut core = None;
    let mut id = String::new();
    let place = match profile.preset.as_str() {
        "pcsx2" => {
            let (serial, crc) = crate::rom_signatures::verified_pcsx2_identity(rom).ok_or(GAME_UNAVAILABLE)?;
            let folder = folder("inis/PCSX2.ini")?;
            let path = folder.join(format!("{serial}_{crc:08X}.ini"));
            let older = folder.join(format!("{crc:08X}.ini"));
            native(if !path.exists() && older.is_file() { older } else { path })
        }
        "duckstation" => {
            let serial = crate::rom_signatures::verified_ps1_disc_id(rom).ok_or(GAME_UNAVAILABLE)?;
            native(folder("settings.ini")?.join(format!("{serial}.ini")))
        }
        "dolphin" => {
            let (id, revision) = crate::rom_signatures::verified_dolphin_disc(rom).ok_or(GAME_UNAVAILABLE)?;
            native(root.join("User/GameSettings").join(format!("{id}r{revision}.ini")))
        }
        "rpcs3" => {
            let serial = crate::rpcs3_database::serial(rom).ok_or(GAME_UNAVAILABLE)?;
            Place::Derived { file: root.join("portable/config/custom_configs").join(format!("config_{serial}.yml")) }
        }
        "azahar" => {
            let title = crate::rom_signatures::verified_azahar_program_id(rom).ok_or(GAME_UNAVAILABLE)?;
            native(root.join("user/config/custom").join(format!("{}.ini", title.to_ascii_uppercase())))
        }
        "eden" => {
            let title = crate::emulators::eden_game_improvements::title(binary, rom).ok_or(GAME_UNAVAILABLE)?;
            native(root.join("user/config/custom").join(format!("{title}.ini")))
        }
        "cemu" => {
            let title = emulation_textures::cemu_title(rom).ok_or(GAME_UNAVAILABLE)?.to_ascii_lowercase();
            Place::Native {
                file: root.join("portable/gameProfiles").join(format!("{title}.ini")),
                base: Some(root.join("gameProfiles/default").join(format!("{title}.ini"))),
            }
        }
        "xbased" => {
            let title = emulation_textures::game_enhancements::xbased_game::title(rom).ok_or(GAME_UNAVAILABLE)?;
            native(root.join("settings").join(format!("{}.ini", title.key())))
        }
        "vita3k" => {
            let title = crate::vita3k_launch::title(rom).map(|title| title.id).or(vita_title.map(str::to_owned)).ok_or(GAME_UNAVAILABLE)?;
            keep(&title, Own::Vita {
                file: root.join("portable/config").join(format!("config_{title}.xml")), global: root.join("portable/config.yml"),
            })
        }
        "ppsspp" => {
            // The choices travel in the configuration copy Aster starts its own PPSSPP with.
            ppsspp_video::managed(binary, profile.arguments.iter().map(String::as_str)).ok_or(GAME_UNAVAILABLE)?;
            match crate::rom_signatures::verified_psp_disc_id(rom) {
                Some(id) => keep(&id, Own::File(root.join("memstick/PSP/SYSTEM").join(format!("{id}_ppsspp.ini")))),
                None => keep(&named()?, Own::None),
            }
        }
        "retroarch" => {
            let stem = retroarch_core(&profile.arguments).ok_or(GAME_UNAVAILABLE)?;
            let content = name(rom.file_stem())?;
            let own = match retroarch_library(&stem) {
                Some(library) => Own::RetroArch {
                    folder: root.join("config").join(library), library: library.to_owned(),
                    directory: name(rom.parent().and_then(Path::file_name)).unwrap_or_default(), content: content.clone(),
                },
                None => Own::None,
            };
            let place = Place::Kept { file: kept.join("retroarch").join(&stem).join(format!("{content}.json")), own };
            core = Some(stem);
            place
        }
        "flycast" => match crate::rom_signatures::verified_dreamcast_disc_id(rom).map(|disc| disc.product.trim().to_owned()) {
            Some(product) if name(Some(product.as_ref())).is_ok() => { id = product.clone(); keep(&product, Own::None) }
            _ => keep(&named()?, Own::None),
        },
        "xenia" => match crate::xenia_achievements::title_from_path(rom) {
            Some(title) => keep(&format!("{title:08X}"), Own::None),
            // An extracted game is always `default.xex`: its folder has the name.
            None if rom.file_stem().is_some_and(|stem| stem.eq_ignore_ascii_case("default")) =>
                keep(&name(rom.parent().and_then(Path::file_name))?, Own::None),
            None => keep(&named()?, Own::None),
        },
        "mame" => keep(&name(rom.file_stem())?, Own::None),
        "mednafen" => keep(&named()?, mednafen_own(root, &name(rom.file_stem())?)),
        "mgba" | "mesen" | "snes9x" | "mupen64plus" => keep(&named()?, Own::None),
        _ => return Err(GAME_UNAVAILABLE),
    };
    let config = GameConfig { place, preset: profile.preset.clone(), root: root.to_path_buf(), core, id };
    let own_file = match &config.place {
        Place::Kept { own: Own::File(file) | Own::Vita { file, .. }, .. } => Some(file.clone()),
        Place::Kept { .. } => None,
        Place::Native { file, .. } | Place::Derived { file } => Some(file.clone()),
    };
    if !safe_target(&config.choices_file()) || own_file.is_some_and(|file| !safe_target(&file)) { return Err(GAME_UNAVAILABLE); }
    if let Place::Derived { file } = &config.place {
        if read_firmware_config(file, READ_ERROR)?.is_some_and(|text| !text.starts_with(crate::rpcs3_database::MARK)) {
            return Err(GAME_OWN_CONFIG);
        }
    }
    Ok(config)
}

/// A flag beside a value of a Qt emulator's per-game file.
fn beside(key: &str) -> [(String, &'static str); 2] {
    [(format!("{key}\\use_global"), "false"), (format!("{key}\\default"), "false")]
}

/// xbased's file for a game has no sections. One written by an older version holds the whole `video` value, which
/// wins over the single settings.
fn xbased_whole_video(row: &Definition, text: &str) -> bool { xbased_flag(row).is_some() && xbased_video(text).is_some() }

fn native_read(row: &Definition, text: &str, section: &str, key: &str) -> Result<Option<String>, &'static str> {
    if row.preset != "xbased" { return Ok(emulator_ini::optional_windows_value(text, section, key).ok_or(READ_ERROR)?.map(str::to_owned)); }
    if xbased_whole_video(row, text) { return read_raw(text, row); }
    Ok(scalar_range(text, Format::Plain, "", key).map(|range| text[range].to_owned()))
}

fn native_write(row: &Definition, text: &mut String, section: &str, key: &str, value: Option<&str>) -> Result<(), &'static str> {
    if row.preset == "xbased" {
        if xbased_whole_video(row, text) { return replace_scalar(text, row, value).ok_or(WRITE_ERROR); }
        if value.is_some() { xbased_mark(text, key).ok_or(WRITE_ERROR)?; }
        return set_line(text, Format::Plain, key, value).ok_or(WRITE_ERROR);
    }
    match value {
        Some(value) => emulator_ini::set_or_add_windows(text, section, key, value),
        None => emulator_ini::clear_windows(text, section, key),
    }.ok_or(WRITE_ERROR)
}

/// The value a native per-game file gives a setting, or None when the game follows the global one.
fn native_value(row: &Definition, text: &str) -> Result<Option<String>, &'static str> {
    let (section, key) = placed(row).ok_or(READ_ERROR)?;
    let read = |key: &str| native_read(row, text, &section, key);
    let value = read(&key)?.map(|value| display(&value));
    if row.format() != Format::Qt { return Ok(value); }
    let is = |value: &Option<String>, wanted: &str| value.as_ref().is_some_and(|value| value.eq_ignore_ascii_case(wanted));
    if !is(&read(&format!("{key}\\use_global"))?, "false") { return Ok(None); }
    let default = read(&format!("{key}\\default"))?;
    // Eden takes a value without its flag for the default one.
    let default = is(&default, "true") || (default.is_none() && row.preset == "eden");
    Ok(Some(value.filter(|_| !default).unwrap_or_else(|| row.fallback.clone())))
}

fn vita_attribute(text: &str, section: &str, attribute: &str) -> Option<Range<usize>> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let config = doc.root_element();
    if !config.has_tag_name("config") { return None; }
    let node = config.children().find(|node| node.has_tag_name(section))?;
    Some(node.attribute_node(attribute)?.range_value())
}

fn escaped(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

fn vita_global(yaml: &str, key: &str, default: &str) -> String {
    scalar_range(yaml, Format::Yaml, "", key).map(|range| display(&yaml[range])).unwrap_or_else(|| default.to_owned())
}

/// `ime-langs` is the one list of the file: `- 4` under the key, or `[4, 2]` beside it.
fn vita_keyboards(yaml: &str) -> Vec<String> {
    let mut lines = yaml.lines().skip_while(|line| !line.starts_with("ime-langs:"));
    let inline = lines.next().and_then(|line| line.split_once(':')).map(|(_, rest)| rest.trim().to_owned()).unwrap_or_default();
    let items: Vec<String> = if inline.starts_with('[') {
        inline.trim_matches(['[', ']']).split(',').map(|item| item.trim().to_owned()).collect()
    } else {
        lines.map_while(|line| line.trim_start().strip_prefix("- ")).map(|item| item.trim().to_owned()).collect()
    };
    let items: Vec<String> = items.into_iter().filter(|item| !item.is_empty() && item.bytes().all(|byte| byte.is_ascii_digit())).collect();
    if items.is_empty() { vec!["4".into()] } else { items }
}

fn vita_section(section: &str, yaml: &str, chosen: &BTreeMap<(String, String), String>) -> String {
    let attributes: String = VITA.iter().filter(|entry| entry.0 == section && entry.1 != "ime-langs").map(|(_, attribute, key, default)| {
        let value = chosen.get(&(section.to_owned(), attribute.to_string())).cloned().unwrap_or_else(|| vita_global(yaml, key, default));
        format!(" {attribute}=\"{}\"", escaped(&value))
    }).collect();
    if section != "system" { return format!("\t<{section}{attributes} />\n"); }
    let keyboards: String = vita_keyboards(yaml).iter().map(|id| format!("\t\t\t<lang>{id}</lang>\n")).collect();
    format!("\t<system{attributes}>\n\t\t<ime-langs>\n{keyboards}\t\t</ime-langs>\n\t</system>\n")
}

fn vita_file(yaml: &str, chosen: &BTreeMap<(String, String), String>) -> String {
    let sections: BTreeSet<&str> = chosen.keys().map(|(section, _)| section.as_str()).collect();
    let body: String = sections.iter().map(|section| vita_section(section, yaml, chosen)).collect();
    format!("<?xml version=\"1.0\"?>\n{VITA_MARK}\n<config>\n{body}</config>\n")
}

impl GameConfig {
    fn choices_file(&self) -> PathBuf {
        match &self.place {
            Place::Native { file, .. } | Place::Derived { file } => crate::rpcs3_database::game_choices_file(file),
            Place::Kept { file, .. } => file.clone(),
        }
    }

    fn choices(&self) -> Result<(Option<String>, GameChoices), &'static str> {
        let text = read_firmware_config(&self.choices_file(), READ_ERROR)?;
        let choices = text.as_deref().map(serde_json::from_str).transpose().map_err(|_| READ_ERROR)?.unwrap_or_default();
        Ok((text, choices))
    }

    /// The settings of this emulator that one game can have, with the core's own when it is RetroArch.
    fn rows(&self) -> impl Iterator<Item = &'static Definition> + '_ {
        definitions().iter().filter(|row| row.preset == self.preset && placed(row).is_some()
            && (row.core.is_none() || row.core == self.core))
    }

    /// The player's per-game file for this setting and the value it gives, when that file would win over Aster's.
    fn own(&self, row: &Definition) -> Result<Option<(PathBuf, Option<String>)>, &'static str> {
        let Place::Kept { own, .. } = &self.place else { return Ok(None); };
        let read = |file: &Path| -> Result<Option<String>, &'static str> {
            if !safe_file(file) { return Ok(None); }
            Ok(read_firmware_config(file, READ_ERROR)?.map(|text| read_raw(&text, row)).transpose()?.flatten())
        };
        Ok(match own {
            Own::None => None,
            Own::File(file) => read(file)?.map(|value| (file.clone(), Some(value))),
            // A game's options file replaces the core's entirely.
            Own::RetroArch { folder, content, .. } if row.core.is_some() => {
                let file = folder.join(format!("{content}.opt"));
                if file.is_file() { let value = read(&file)?; Some((file, value)) } else { None }
            }
            // The overrides for the game, its folder and the core are read last, the game's over the others.
            Own::RetroArch { folder, library, directory, content } => {
                let file = folder.join(format!("{content}.cfg"));
                let mut found = None;
                for name in [content, directory, library] {
                    if name.is_empty() || found.is_some() { continue; }
                    found = read(&folder.join(format!("{name}.cfg")))?;
                }
                found.map(|value| (file, Some(value)))
            }
            Own::Vita { file, .. } => match read_firmware_config(file, READ_ERROR)?.filter(|text| !text.contains(VITA_MARK)) {
                Some(text) => {
                    let (section, key) = placed(row).ok_or(READ_ERROR)?;
                    Some((file.clone(), vita_attribute(&text, &section, &key).map(|range| text[range].to_owned())))
                }
                None => None,
            },
        })
    }

    /// The value in force for this game alone, and Aster's choice when it is the one in force.
    fn state(&self, row: &Definition, choices: &GameChoices) -> Result<(Option<String>, Option<String>), &'static str> {
        let choice = choices.values.get(&row.id()).map(|choice| display(&choice.raw));
        let stored = match &self.place {
            Place::Derived { .. } => return Ok((choice.clone(), choice)),
            Place::Native { file, base } => {
                let text = match (read_firmware_config(file, READ_ERROR)?, base) {
                    (None, Some(base)) => read_firmware_config(base, READ_ERROR)?,
                    (text, _) => text,
                };
                native_value(row, text.as_deref().unwrap_or_default())?
            }
            Place::Kept { .. } => match self.own(row)? {
                Some((_, value)) => value.as_deref().map(display),
                None => return Ok((choice.clone(), choice)),
            },
        };
        // A value changed since inside the emulator is the player's.
        let chosen = choice.filter(|choice| stored.as_ref() == Some(choice));
        Ok((stored, chosen))
    }

    fn change(&self, id: &str, value: Option<&str>) -> Result<(), &'static str> {
        let row = self.rows().find(|row| row.id() == id).ok_or(WRITE_ERROR)?;
        if value.is_some_and(|value| !row.options.iter().any(|(id, _)| id == value)) { return Err(WRITE_ERROR); }
        let (section, key) = placed(row).ok_or(WRITE_ERROR)?;
        let (stored, mut choices) = self.choices()?;
        let old = choices.values.remove(id);
        let mut next = value.map(|value| GameChoice { section, key, raw: value.to_owned(), ..GameChoice::default() });
        match &self.place {
            Place::Derived { file } => create_folder(file)?,
            Place::Native { file, base } => {
                create_folder(file)?;
                self.change_native(row, file, base.as_deref(), old, &mut next, &mut choices.created)?;
            }
            Place::Kept { file, .. } => {
                create_folder(file)?;
                if let Some((own, _)) = self.own(row)? { self.change_own(row, &own, old, &mut next)?; }
            }
        }
        if let Some(next) = next { choices.values.insert(id.to_owned(), next); }
        let text = serde_json::to_string_pretty(&choices).map_err(|_| WRITE_ERROR)?;
        write_emulator_config(&self.choices_file(), stored.as_deref(), &text, WRITE_ERROR)?;
        self.sync_vita(&choices)
    }

    fn change_native(
        &self, row: &Definition, file: &Path, base: Option<&Path>, old: Option<GameChoice>, next: &mut Option<GameChoice>, created: &mut bool,
    ) -> Result<(), &'static str> {
        let (section, key) = placed(row).ok_or(WRITE_ERROR)?;
        let original = read_firmware_config(file, READ_ERROR)?;
        let bundled = base.map(|base| read_firmware_config(base, READ_ERROR)).transpose()?.flatten().unwrap_or_default();
        let mut text = original.clone().unwrap_or_else(|| bundled.clone());
        let current = native_read(row, &text, &section, &key)?;
        let in_force = native_value(row, &text)?;
        let owned = old.as_ref().is_some_and(|choice| in_force.as_deref() == Some(display(&choice.raw).as_str()));
        let flags = if row.format() == Format::Qt { beside(&key).to_vec() } else { Vec::new() };
        let (previous, before) = match old {
            Some(old) if owned => (old.previous, old.beside),
            _ => {
                let mut before = BTreeMap::new();
                for (flag, _) in &flags {
                    before.insert(flag.clone(), native_read(row, &text, &section, flag)?);
                }
                (current, before)
            }
        };
        let write = |text: &mut String, key: &str, value: Option<&str>| native_write(row, text, &section, key, value);
        if let Some(next) = next {
            write(&mut text, &key, Some(&next.raw))?;
            for (flag, value) in &flags { write(&mut text, flag, Some(value))?; }
            next.previous = previous;
            next.beside = before;
            *created |= original.is_none();
        } else if owned {
            write(&mut text, &key, previous.as_deref())?;
            for (flag, value) in &before { write(&mut text, flag, value.as_deref())?; }
            // Empty sections and notes are all that is left of a file Aster made.
            let content = |text: &str| text.lines().map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with(['[', '#']) && !line.starts_with("shaders.reset="))
                .map(str::to_owned).collect::<Vec<_>>();
            if *created && content(&text) == content(&bundled) {
                *created = false;
                return if original.is_some() { fs::remove_file(file).map_err(|_| WRITE_ERROR) } else { Ok(()) };
            }
        } else { return Ok(()); }
        write_emulator_config(file, original.as_deref(), &text, WRITE_ERROR).map(|_| ())
    }

    /// The setting is already in a file the player made in the emulator, which wins over anything Aster passes.
    fn change_own(&self, row: &Definition, file: &Path, old: Option<GameChoice>, next: &mut Option<GameChoice>) -> Result<(), &'static str> {
        let original = read_firmware_config(file, READ_ERROR)?;
        let mut text = original.clone().unwrap_or_default();
        let (section, key) = placed(row).ok_or(WRITE_ERROR)?;
        let vita = match &self.place { Place::Kept { own: Own::Vita { global, .. }, .. } => Some(global), _ => None };
        let current = if vita.is_some() {
            vita_attribute(&text, &section, &key).map(|range| text[range].to_owned())
        } else { read_raw(&text, row)? };
        let owned = old.as_ref().is_some_and(|choice| current.as_deref().map(display) == Some(display(&choice.raw)));
        let previous = match old { Some(old) if owned => old.previous, _ => current.clone() };
        let wanted = match next {
            Some(next) => {
                next.previous = previous;
                Some(typed_value(row, &next.raw, current.as_deref()))
            }
            None if owned => previous,
            None => return Ok(()),
        };
        match vita {
            Some(global) => {
                let yaml = read_firmware_config(global, READ_ERROR)?.unwrap_or_default();
                let value = wanted.map(|value| display(&value)).unwrap_or_else(|| vita_global(&yaml, &row.key, &row.fallback));
                match vita_attribute(&text, &section, &key) {
                    Some(range) => text.replace_range(range, &escaped(&value)),
                    None if !text.contains(&format!("<{section}")) => {
                        let end = text.rfind("</config>").ok_or(WRITE_ERROR)?;
                        text.insert_str(end, &vita_section(&section, &yaml, &BTreeMap::from([((section.clone(), key.clone()), value)])));
                    }
                    None => return Err(WRITE_ERROR),
                }
            }
            None => replace_scalar(&mut text, row, wanted.as_deref()).ok_or(WRITE_ERROR)?,
        }
        if text.trim().is_empty() {
            return if original.is_some() { fs::remove_file(file).map_err(|_| WRITE_ERROR) } else { Ok(()) };
        }
        write_emulator_config(file, original.as_deref(), &text, WRITE_ERROR).map(|_| ())
    }

    /// Vita3K's file for this game, made again from the global settings as they are now plus the game's choices.
    fn sync_vita(&self, choices: &GameChoices) -> Result<(), &'static str> {
        let Place::Kept { own: Own::Vita { file, global }, .. } = &self.place else { return Ok(()); };
        let original = read_firmware_config(file, READ_ERROR)?;
        if original.as_deref().is_some_and(|text| !text.contains(VITA_MARK)) { return Ok(()); }
        if choices.values.is_empty() {
            return if original.is_some() { fs::remove_file(file).map_err(|_| WRITE_ERROR) } else { Ok(()) };
        }
        let yaml = read_firmware_config(global, READ_ERROR)?.unwrap_or_default();
        let chosen = choices.values.values().map(|choice| ((choice.section.clone(), choice.key.clone()), display(&choice.raw))).collect();
        create_folder(file)?;
        write_emulator_config(file, original.as_deref(), &vita_file(&yaml, &chosen), WRITE_ERROR).map(|_| ())
    }
}

fn create_folder(file: &Path) -> Result<(), &'static str> {
    let folder = file.parent().ok_or(WRITE_ERROR)?;
    if !folder.exists() { fs::create_dir_all(folder).map_err(|_| WRITE_ERROR)?; }
    if folder.is_dir() && rom_discovery::plain_path(folder) { Ok(()) } else { Err(WRITE_ERROR) }
}

pub(super) fn rows(subject: &Subject, settings: &Settings, kept: &Path) -> Result<Vec<NativeRow>, &'static str> {
    let root = root(subject.profile, subject.binary).ok_or(UNAVAILABLE)?;
    let config = game_config(subject, &root, kept)?;
    let (_, choices) = config.choices()?;
    let mut all = super::rows(subject.profile, settings)?;
    all.extend(config.rows().filter(|row| row.game).map(NativeRow::unset));
    let result: Vec<_> = all.into_iter().filter_map(|mut native| {
        let row = config.rows().find(|row| row.id() == native.id)?;
        let (stored, chosen) = config.state(row, &choices).ok()?;
        native.selected = chosen;
        // A value the player wrote in the emulator's own per-game page is shown as what the game uses.
        if let Some(value) = stored { native.effective = value; }
        native.general = false;
        Some(native)
    }).collect();
    if result.is_empty() { return Err(GAME_UNAVAILABLE); }
    Ok(result)
}

/// One setting of the game, or with no key every choice made for it taken back.
pub(super) fn save(subject: &Subject, kept: &Path, key: Option<&str>, value: Option<&str>) -> Result<(), &'static str> {
    let root = root(subject.profile, subject.binary).ok_or(UNAVAILABLE)?;
    let config = game_config(subject, &root, kept)?;
    let Some(key) = key else {
        for key in config.choices()?.1.values.keys() { config.change(key, None)?; }
        return Ok(());
    };
    config.change(key, value)
}

/// The choices of the game being started.
pub(in crate::emulators) struct GameLaunch { config: GameConfig, choices: GameChoices, chosen: Vec<(&'static Definition, String)> }

/// The game's own values join the ones the player fixed in the emulator's settings, so that nothing Aster works
/// out by itself (resolution, aspect, audio) goes over them.
pub(in crate::emulators) fn for_launch(subject: &Subject, kept: &Path, native: &mut Overrides) -> Option<GameLaunch> {
    let root = root(subject.profile, subject.binary)?;
    let config = game_config(subject, &root, kept).ok()?;
    let (_, choices) = config.choices().ok()?;
    let mut chosen = Vec::new();
    for row in config.rows() {
        let Ok((stored, choice)) = config.state(row, &choices) else { continue; };
        if let Some(value) = &stored {
            native.0.insert(format!("{}|{}", row.section, row.key), value.clone());
            // xbased's launch options go by the names a game's file uses.
            if row.preset == "xbased" { if let Some((_, key)) = placed(row) { native.0.insert(format!("|{key}"), value.clone()); } }
        }
        if let Some(value) = choice { chosen.push((row, value)); }
    }
    Some(GameLaunch { config, choices, chosen })
}

fn flat(text: &str) -> BTreeMap<String, String> {
    text.lines().filter_map(|line| line.split_once('=')).filter(|(key, _)| !key.trim_start().starts_with('#'))
        .map(|(key, value)| (key.trim().to_owned(), display(value.trim()))).collect()
}

/// What the last launch of the game gave RetroArch: its options before the choices, and which ones were chosen.
#[derive(Deserialize, Serialize, Default)]
struct OptionsSnapshot { global: BTreeMap<String, String>, chosen: BTreeSet<String> }

/// RetroArch writes the options file it was given when the game closes. An option the player changed in its menu
/// while playing stays with the game, one changed since in the global settings follows them, a choice made in
/// Aster wins.
fn core_options(global: &BTreeMap<String, String>, session: &BTreeMap<String, String>, last: &OptionsSnapshot, chosen: &BTreeMap<String, String>)
    -> BTreeMap<String, String> {
    let mut options = global.clone();
    for (key, value) in session {
        if !last.chosen.contains(key) && global.get(key) == last.global.get(key) { options.insert(key.clone(), value.clone()); }
    }
    options.extend(chosen.clone());
    options
}

impl GameLaunch {
    pub(in crate::emulators) fn count(&self) -> usize { self.chosen.len() }

    /// PPSSPP's choices as section, key and value, for the configuration copy of this launch.
    pub(in crate::emulators) fn values(&self) -> Vec<(&str, &str, &str)> {
        self.chosen.iter().map(|(row, value)| (row.section.as_str(), row.key.as_str(), value.as_str())).collect()
    }

    fn write_beside(&self, extension: &str, text: &str) -> Result<String, &'static str> {
        let Place::Kept { file, .. } = &self.config.place else { return Err(WRITE_ERROR); };
        let path = file.with_file_name(format!("{}.{extension}", file.file_stem().and_then(|stem| stem.to_str()).ok_or(WRITE_ERROR)?));
        if !safe_target(&path) { return Err(WRITE_ERROR); }
        write_emulator_config(&path, read_firmware_config(&path, READ_ERROR)?.as_deref(), text, WRITE_ERROR)?;
        path.to_str().map(str::to_owned).ok_or(WRITE_ERROR)
    }

    /// The choices of the emulators started with options on the command line, or with a file made for the game.
    pub(in crate::emulators) fn arguments(&self, args: &mut Vec<String>) -> Result<(), &'static str> {
        if self.config.preset == "vita3k" { return self.config.sync_vita(&self.choices); }
        if self.chosen.is_empty() { return Ok(()); }
        let mut first = Vec::new();
        match self.config.preset.as_str() {
            // Neither a command-line value nor the file it names is saved in these emulators' configurations.
            "xenia" => first.extend(self.chosen.iter().map(|(row, value)| format!("--{}={value}", row.key))),
            "flycast" => {
                let global = read_firmware_config(&self.config.root.join("emu.cfg"), READ_ERROR)?.unwrap_or_default();
                let id = &self.config.id;
                let own = !id.is_empty() && global.lines().any(|line| line.trim() == format!("[{id}]"));
                for (row, value) in &self.chosen {
                    first.extend(["-config".to_owned(), format!("{}:{}={value}", row.section, row.key)]);
                    // A game with its own settings in Flycast is read from its section alone.
                    if own { first.extend(["-config".to_owned(), format!("{id}:{}.{}={value}", row.section, row.key)]); }
                }
            }
            "mgba" => for (row, value) in &self.chosen { first.extend(["-C".to_owned(), format!("{}={value}", row.key)]); },
            "mesen" => {
                first.push("--doNotSaveSettings".to_owned());
                first.extend(self.chosen.iter().map(|(row, value)| format!("--{}.{}={value}", row.section, row.key)));
            }
            "mupen64plus" => {
                ensure_emulator_flag(args, &["--nosaveoptions"], "--nosaveoptions");
                for (row, value) in &self.chosen { first.extend(["--set".to_owned(), format!("{}[{}]={value}", row.section, row.key)]); }
            }
            "mednafen" => {
                let text: String = self.chosen.iter().map(|(row, value)| format!("{} {value}\n", row.key)).collect();
                first.extend(["-ovconfig".to_owned(), self.write_beside("cfg", &text)?]);
            }
            "snes9x" => {
                // «Lock» keeps Snes9x from saving this game's values into the global file when it closes.
                let mut text = String::from("[Config]\nLock = TRUE\n");
                for (row, value) in &self.chosen {
                    emulator_ini::set_or_add(&mut text, &row.section, &row.key, value).ok_or(WRITE_ERROR)?;
                }
                first.extend(["-conf".to_owned(), self.write_beside("conf", &text)?]);
            }
            // The machine stays first and MAME takes the last value of a repeated option.
            "mame" => for (row, value) in &self.chosen {
                let switch = row.options.len() == 2 && row.options.iter().all(|(id, _)| matches!(id.as_str(), "0" | "1"));
                match (switch, value.as_str()) {
                    (true, "0") => args.push(format!("-no{}", row.key)),
                    (true, _) => args.push(format!("-{}", row.key)),
                    _ => args.extend([format!("-{}", row.key), value.clone()]),
                }
            },
            _ => {}
        }
        args.splice(0..0, first);
        Ok(())
    }

    /// Adds the choices to the configuration Aster lays over RetroArch's for one launch, which is never saved.
    pub(in crate::emulators) fn retroarch(&self, config: &mut String) -> Result<(), &'static str> {
        let settings: BTreeMap<&str, &str> = self.chosen.iter().filter(|(row, _)| row.core.is_none())
            .map(|(row, value)| (row.key.as_str(), value.as_str())).collect();
        if !settings.is_empty() {
            *config = config.lines().filter(|line| line.split_once('=').is_none_or(|(key, _)| !settings.contains_key(key.trim())))
                .map(|line| format!("{line}\n")).collect();
            for (key, value) in settings { config.push_str(&format!("{key} = \"{value}\"\n")); }
        }
        let chosen: BTreeMap<String, String> = self.chosen.iter().filter(|(row, _)| row.core.is_some())
            .map(|(row, value)| (row.key.clone(), value.clone())).collect();
        let Place::Kept { file, own: Own::RetroArch { folder, library, directory, content } } = &self.config.place else { return Ok(()); };
        // The game's options file made in RetroArch already holds the choices.
        if chosen.is_empty() || folder.join(format!("{content}.opt")).is_file() { return Ok(()); }
        let read = |path: PathBuf| -> Result<Option<String>, &'static str> {
            if safe_target(&path) { read_firmware_config(&path, READ_ERROR) } else { Ok(None) }
        };
        let mut global = None;
        for path in [folder.join(format!("{directory}.opt")), folder.join(format!("{library}.opt")), self.config.root.join("retroarch-core-options.cfg")] {
            if global.is_none() { global = read(path)?; }
        }
        let global = flat(&global.unwrap_or_default());
        let last: OptionsSnapshot = read(file.with_file_name(format!("{content}.options.json")))?
            .and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let session = flat(&read(file.with_file_name(format!("{content}.opt")))?.unwrap_or_default());
        let options = core_options(&global, &session, &last, &chosen);
        let text: String = options.iter().map(|(key, value)| format!("{key} = \"{value}\"\n")).collect();
        let snapshot = OptionsSnapshot { global, chosen: chosen.into_keys().collect() };
        self.write_beside("options.json", &serde_json::to_string_pretty(&snapshot).map_err(|_| WRITE_ERROR)?)?;
        let path = self.write_beside("opt", &text)?.replace('\\', "/");
        config.push_str(&format!("game_specific_options = \"false\"\nglobal_core_options = \"true\"\ncore_options_path = \"{path}\"\n"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("aster-game-settings-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn write(&self, file: &str, text: &str) -> PathBuf {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
        fn read(&self, file: &str) -> String { fs::read_to_string(self.0.join(file)).unwrap() }
        fn config(&self, preset: &str, place: Place, core: Option<&str>) -> GameConfig {
            GameConfig { place, preset: preset.into(), root: self.0.clone(), core: core.map(str::to_owned), id: String::new() }
        }
        fn kept(&self, preset: &str, own: Own) -> GameConfig {
            self.config(preset, Place::Kept { file: self.0.join("kept/game.json"), own }, None)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn row(preset: &str, key: &str) -> &'static Definition {
        definitions().iter().find(|row| row.preset == preset && row.key == key).unwrap()
    }

    fn launch(config: GameConfig) -> GameLaunch {
        let (_, choices) = config.choices().unwrap();
        let chosen = config.rows().filter_map(|row| Some((row, config.state(row, &choices).ok()?.1?))).collect();
        GameLaunch { config, choices, chosen }
    }

    fn arguments(config: GameConfig, args: &[&str]) -> Vec<String> {
        let mut args = args.iter().map(|arg| arg.to_string()).collect();
        launch(config).arguments(&mut args).unwrap();
        args
    }

    #[test]
    fn every_emulator_but_melonds_has_settings_per_game() {
        for emulator in crate::emulators::DETECTABLE {
            let any = definitions().iter().any(|row| row.preset == emulator.id && placed(row).is_some());
            assert_eq!(any, emulator.id != "melonds", "{}", emulator.id);
        }
        assert!(placed(row("pcsx2", "EnableWideScreenPatches")).is_none());
        assert!(placed(row("azahar", "output_type")).is_none());
        assert!(placed(row("vita3k", "performance-overlay")).is_none());
        for row in definitions().iter().filter(|row| row.game) { assert!(placed(row).is_some(), "{}", row.id()); }
    }

    #[test]
    fn a_native_file_takes_and_gives_back_each_choice() {
        for (preset, key, value, before, during) in [
            ("pcsx2", "upscale_multiplier", "3", "[EmuCore/GS]\r\nRenderer=12\r\n; mine\r\n", "upscale_multiplier = 3"),
            ("dolphin", "InternalResolution", "3", "[Core]\nCPUThread = True\n[Video_Settings]\nMSAA = 4\n", "InternalResolution = 3"),
            ("azahar", "resolution_factor", "3", "[Renderer]\nresolution_factor\\use_global=true\nother=6\n", "resolution_factor\\use_global=false"),
            ("eden", "resolution_setup", "2", "[Renderer]\nresolution_setup\\use_global=true\nother=6\n", "resolution_setup\\default = false"),
        ] {
            let folder = Folder::new(preset);
            let file = folder.write("game.ini", before);
            let config = folder.config(preset, Place::Native { file: file.clone(), base: None }, None);
            let row = row(preset, key);
            assert_eq!(config.state(row, &config.choices().unwrap().1).unwrap(), (None, None), "{preset}");
            config.change(&row.id(), Some(value)).unwrap();
            let text = folder.read("game.ini");
            assert!(text.contains(during), "{preset}: {text}");
            let set = Some(value.to_owned());
            assert_eq!(config.state(row, &config.choices().unwrap().1).unwrap(), (set.clone(), set), "{preset}");
            config.change(&row.id(), None).unwrap();
            assert_eq!(folder.read("game.ini"), before, "{preset}");
        }
    }

    #[test]
    fn a_value_changed_in_the_emulator_stays_with_the_player() {
        let folder = Folder::new("player");
        let file = folder.write("game.ini", "[EmuCore/GS]\nupscale_multiplier=2\n");
        let config = folder.config("pcsx2", Place::Native { file: file.clone(), base: None }, None);
        let row = row("pcsx2", "upscale_multiplier");
        config.change(&row.id(), Some("3")).unwrap();
        config.change(&row.id(), Some("4")).unwrap();
        fs::write(&file, "[EmuCore/GS]\nupscale_multiplier=6\n").unwrap();
        assert_eq!(config.state(row, &config.choices().unwrap().1).unwrap(), (Some("6".into()), None));
        config.change(&row.id(), None).unwrap();
        assert_eq!(folder.read("game.ini"), "[EmuCore/GS]\nupscale_multiplier=6\n");
    }

    #[test]
    fn xbased_settings_join_the_patches_of_the_game() {
        let folder = Folder::new("xbased");
        let before = "# This game's own options\n\nmod=widescreen.ips\nscale=2\n";
        let file = folder.write("settings/4D530004.1.ini", before);
        let config = folder.config("xbased", Place::Native { file, base: None }, None);
        let (wide, shaders) = (row("xbased", "video#10000"), row("xbased", "shaders"));
        config.change(&wide.id(), Some("1")).unwrap();
        assert_eq!(folder.read("settings/4D530004.1.ini"), format!("{before}widescreen=1\n"));
        config.change(&wide.id(), None).unwrap();
        assert_eq!(folder.read("settings/4D530004.1.ini"), before);
        config.change(&shaders.id(), Some("sync")).unwrap();
        assert_eq!(folder.read("settings/4D530004.1.ini"), format!("{before}shaders.reset=6\nshaders=sync\n"));

        let made = folder.0.join("settings/4D530005.1.ini");
        let config = folder.config("xbased", Place::Native { file: made.clone(), base: None }, None);
        config.change(&shaders.id(), Some("sync")).unwrap();
        config.change(&shaders.id(), None).unwrap();
        assert!(!made.exists());
    }

    #[test]
    fn cemu_starts_from_its_bundled_profile_and_the_made_file_goes_away() {
        let folder = Folder::new("cemu");
        let base = folder.write("default.ini", "# Game\n[CPU]\ncpuMode = 1\n");
        let file = folder.0.join("gameProfiles/0005000010101010.ini");
        let config = folder.config("cemu", Place::Native { file: file.clone(), base: Some(base) }, None);
        let (cpu, api) = (row("cemu", "cpuMode"), row("cemu", "api"));
        assert_eq!(config.state(cpu, &GameChoices::default()).unwrap(), (Some("1".into()), None));
        config.change(&api.id(), Some("0")).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# Game\n[CPU]\ncpuMode = 1\n") && text.contains("[Graphics]\ngraphics_api = 0"), "{text}");
        config.change(&cpu.id(), Some("3")).unwrap();
        config.change(&api.id(), None).unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("cpuMode = 3"));
        config.change(&cpu.id(), None).unwrap();
        assert!(!file.exists());
        assert_eq!(folder.read("default.ini"), "# Game\n[CPU]\ncpuMode = 1\n");
    }

    #[test]
    fn command_line_emulators_get_the_choices_and_their_configuration_stays() {
        for (preset, key, value, global, given, expected) in [
            ("xenia", "draw_resolution_scale_x", "2", "xenia-canary.config.toml", vec!["game.iso"], vec!["--draw_resolution_scale_x=2", "game.iso"]),
            ("flycast", "rend.Resolution", "960", "emu.cfg", vec!["game.gdi"], vec!["-config", "config:rend.Resolution=960", "game.gdi"]),
            ("mgba", "volume", "128", "config.ini", vec!["game.gba"], vec!["-C", "volume=128", "game.gba"]),
            ("mesen", "MasterVolume", "50", "settings.json", vec!["game.nes"], vec!["--doNotSaveSettings", "--Audio.MasterVolume=50", "game.nes"]),
            ("mupen64plus", "R4300Emulator", "1", "mupen64plus.cfg", vec!["game.z64"], vec!["--set", "Core[R4300Emulator]=1", "--nosaveoptions", "game.z64"]),
            ("mame", "waitvsync", "1", "mame.ini", vec!["pacman", "-rompath", "x;roms"], vec!["pacman", "-rompath", "x;roms", "-waitvsync"]),
            ("mame", "keepaspect", "0", "mame.ini", vec!["pacman"], vec!["pacman", "-nokeepaspect"]),
            ("mame", "frameskip", "2", "mame.ini", vec!["pacman"], vec!["pacman", "-frameskip", "2"]),
        ] {
            let folder = Folder::new(&format!("{preset}-{key}"));
            folder.write(global, "# untouched\n");
            let row = row(preset, key);
            assert!(row.options.iter().any(|(id, _)| id == value), "{preset} {key}");
            folder.kept(preset, Own::None).change(&row.id(), Some(value)).unwrap();
            assert_eq!(arguments(folder.kept(preset, Own::None), &given), expected, "{preset}");
            folder.kept(preset, Own::None).change(&row.id(), None).unwrap();
            assert_eq!(arguments(folder.kept(preset, Own::None), &given), given, "{preset}");
            assert_eq!(folder.read(global), "# untouched\n", "{preset}");
        }
    }

    #[test]
    fn flycast_also_reaches_a_section_the_player_made_for_the_game() {
        let folder = Folder::new("flycast-own");
        folder.write("emu.cfg", "[config]\nrend.Resolution = 480\n[T1234N]\nconfig.rend.Resolution = 720\n");
        let mut config = folder.kept("flycast", Own::None);
        config.id = "T1234N".into();
        config.change(&row("flycast", "rend.Resolution").id(), Some("960")).unwrap();
        assert_eq!(arguments(config, &["game.gdi"])[2..4], ["-config", "T1234N:config.rend.Resolution=960"]);
    }

    #[test]
    fn mednafen_and_snes9x_read_a_file_of_the_game() {
        let folder = Folder::new("files");
        let config = folder.kept("mednafen", Own::None);
        config.change(&row("mednafen", "sound.volume").id(), Some("65")).unwrap();
        let args = arguments(config, &["game.sfc"]);
        assert_eq!((args[0].as_str(), args[2].as_str()), ("-ovconfig", "game.sfc"));
        assert_eq!(fs::read_to_string(&args[1]).unwrap(), "sound.volume 65\n");

        let folder = Folder::new("snes9x");
        let config = folder.kept("snes9x", Own::None);
        config.change(&row("snes9x", "FrameRate").id(), Some("ON")).unwrap();
        let args = arguments(config, &["game.sfc"]);
        assert_eq!(args[0], "-conf");
        let text = fs::read_to_string(&args[1]).unwrap();
        assert_eq!(emulator_ini::exact_value(&text, "Config", "Lock"), Some("TRUE"));
        assert_eq!(emulator_ini::exact_value(&text, "Display", "FrameRate"), Some("ON"));
    }

    #[test]
    fn a_setting_in_the_players_per_game_file_is_changed_there() {
        let folder = Folder::new("ppsspp");
        let before = "[Graphics]\r\nInternalResolution = 2\r\nFrameSkip = 0\r\n";
        let file = folder.write("ULUS10041_ppsspp.ini", before);
        let config = folder.kept("ppsspp", Own::File(file));
        let (scale, sound) = (row("ppsspp", "InternalResolution"), row("ppsspp", "GameVolume"));
        config.change(&scale.id(), Some("3")).unwrap();
        config.change(&sound.id(), Some("50")).unwrap();
        assert_eq!(folder.read("ULUS10041_ppsspp.ini"), before.replace("InternalResolution = 2", "InternalResolution = 3"));
        assert_eq!(launch(folder.kept("ppsspp", Own::File(folder.0.join("ULUS10041_ppsspp.ini")))).values(),
            [("Graphics", "InternalResolution", "3"), ("Sound", "GameVolume", "50")]);
        config.change(&scale.id(), None).unwrap();
        config.change(&sound.id(), None).unwrap();
        assert_eq!(folder.read("ULUS10041_ppsspp.ini"), before);
    }

    #[test]
    fn vita_file_holds_whole_sections_and_leaves_the_players_alone() {
        let folder = Folder::new("vita");
        let global = folder.write("portable/config.yml", "---\nresolution-multiplier: 2\nv-sync: false\nsys-lang: 5\nime-langs:\n  - 4\n  - 2\n");
        let file = folder.0.join("portable/config/config_PCSB00001.xml");
        let own = || Own::Vita { file: file.clone(), global: global.clone() };
        let (scale, language) = (row("vita3k", "resolution-multiplier"), row("vita3k", "sys-lang"));
        let config = folder.kept("vita3k", own());
        config.change(&scale.id(), Some("3")).unwrap();
        config.change(&language.id(), Some("2")).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let doc = roxmltree::Document::parse(&text).unwrap();
        let section = |name: &str| doc.root_element().children().find(|node| node.has_tag_name(name));
        assert_eq!(section("gpu").unwrap().attribute("resolution-multiplier"), Some("3"));
        assert_eq!(section("gpu").unwrap().attribute("v-sync"), Some("false"));
        assert_eq!(section("gpu").unwrap().attribute("memory-mapping"), Some("double-buffer"));
        assert_eq!(section("system").unwrap().attribute("sys-lang"), Some("2"));
        assert_eq!(section("system").unwrap().descendants().filter(|node| node.has_tag_name("lang")).count(), 2);
        assert!(section("audio").is_none());
        config.change(&scale.id(), None).unwrap();
        config.change(&language.id(), None).unwrap();
        assert!(!file.exists());

        let mine = "<?xml version=\"1.0\"?>\n<config>\n\t<gpu backend-renderer=\"OpenGL\" resolution-multiplier=\"1\" />\n</config>\n";
        fs::write(&file, mine).unwrap();
        config.change(&scale.id(), Some("4")).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), mine.replace("multiplier=\"1\"", "multiplier=\"4\""));
        config.change(&scale.id(), None).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), mine);
    }

    #[test]
    fn retroarch_lays_the_choices_over_one_launch() {
        let folder = Folder::new("retroarch");
        let core = folder.write("config/Snes9x/Snes9x.opt", "snes9x_region = \"auto\"\nsnes9x_other = \"1\"\n");
        let before = fs::read_to_string(&core).unwrap();
        let config = || folder.config("retroarch", Place::Kept { file: folder.0.join("kept/Game.json"), own: Own::RetroArch {
            folder: folder.0.join("config/Snes9x"), library: "Snes9x".into(), directory: "snes".into(), content: "Game".into(),
        } }, Some("snes9x_libretro"));
        config().change(&row("retroarch", "video_smooth").id(), Some("true")).unwrap();
        config().change(&row("retroarch", "snes9x_region").id(), Some("pal")).unwrap();
        assert!(config().change(&row("retroarch", "bsnes_ppu_fast").id(), Some("OFF")).is_err());
        let mut text = "video_smooth = \"false\"\npause_nonactive = \"true\"\n".to_owned();
        launch(config()).retroarch(&mut text).unwrap();
        assert!(text.starts_with("pause_nonactive = \"true\"\nvideo_smooth = \"true\"\ngame_specific_options = \"false\"\n"), "{text}");
        assert!(!text.contains('\\'));
        assert_eq!(folder.read("kept/Game.opt"), "snes9x_other = \"1\"\nsnes9x_region = \"pal\"\n");
        assert_eq!(fs::read_to_string(&core).unwrap(), before);

        // An override the player made for the game is where the setting is changed.
        folder.write("config/Snes9x/Game.cfg", "video_smooth = \"false\"\n");
        assert_eq!(config().state(row("retroarch", "video_smooth"), &config().choices().unwrap().1).unwrap(), (Some("false".into()), None));
        config().change(&row("retroarch", "video_smooth").id(), Some("true")).unwrap();
        assert_eq!(folder.read("config/Snes9x/Game.cfg"), "video_smooth = \"true\"\n");
    }

    #[test]
    fn options_changed_while_playing_stay_with_the_game() {
        let map = |items: &[(&str, &str)]| items.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect::<BTreeMap<_, _>>();
        let last = OptionsSnapshot { global: map(&[("a", "1"), ("b", "1"), ("c", "1")]), chosen: BTreeSet::from(["c".to_owned()]) };
        // a was changed in RetroArch's menu, b in the global settings, c is no longer chosen, d is.
        let options = core_options(&map(&[("a", "1"), ("b", "2"), ("c", "1")]), &map(&[("a", "9"), ("b", "1"), ("c", "5")]), &last, &map(&[("d", "4")]));
        assert_eq!(options, map(&[("a", "9"), ("b", "2"), ("c", "1"), ("d", "4")]));
    }

    #[test]
    fn games_are_told_apart_by_what_identifies_them() {
        assert_eq!(retroarch_core(&["-L".into(), r"cores\snes9x_libretro.dll".into(), "{rom}".into()]).as_deref(), Some("snes9x_libretro"));
        assert_eq!(retroarch_library("genesis_plus_gx_libretro"), Some("Genesis Plus GX"));
        assert!(name(Some("a:b".as_ref())).is_err());
        assert_eq!(vita_keyboards("ime-langs: [4, 1]\n"), ["4", "1"]);
        assert_eq!(vita_keyboards("other: 1\n"), ["4"]);
    }
}
