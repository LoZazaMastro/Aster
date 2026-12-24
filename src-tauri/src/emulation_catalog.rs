//! Static console identifiers, format hints and emulator choices shared by emulation flows.
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Console {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) manufacturer: &'static str,
    /// First commercial launch. Arcade represents a category of machines.
    pub(crate) year: Option<u16>,
    /// Icon identifier for the interface's console icon resolver.
    pub(crate) icon: &'static str,
    pub(crate) aliases: &'static [&'static str],
    /// Extensions that can identify this console without a folder hint.
    pub(crate) unique_extensions: &'static [&'static str],
    /// Use these extensions only with stronger evidence, such as a folder or signature.
    pub(crate) shared_extensions: &'static [&'static str],
    pub(crate) default_emulator: &'static str,
    pub(crate) alternatives: &'static [&'static str],
    /// Existing emulator profile id consumed by the old guided setup.
    pub(crate) legacy_preset: Option<&'static str>,
    pub(crate) bios: &'static [BiosRequirement],
    pub(crate) graphics: Graphics,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BiosRequirement {
    pub(crate) name: &'static str,
    pub(crate) filename: Option<&'static str>,
    pub(crate) sizes: &'static [u64],
    /// An absent digest means this entry is a requirement hint, not a verified image.
    pub(crate) sha256: Option<&'static str>,
    /// A regional requirement applies only to games in that region.
    pub(crate) region: Option<&'static str>,
    pub(crate) required: bool,
    pub(crate) via_emulator: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Graphics {
    pub(crate) internal_resolution: bool,
    pub(crate) widescreen: bool,
    pub(crate) filters: bool,
}

const PIXEL: Graphics = Graphics {
    internal_resolution: false,
    widescreen: false,
    filters: true,
};

const SCALED: Graphics = Graphics {
    internal_resolution: true,
    widescreen: false,
    filters: true,
};

const SCALED_WIDE: Graphics = Graphics {
    internal_resolution: true,
    widescreen: true,
    filters: true,
};

const FDS_BIOS: &[BiosRequirement] = &[BiosRequirement {
    name: "Famicom Disk System BIOS",
    filename: Some("disksys.rom"),
    sizes: &[8192],
    sha256: None,
    region: None,
    required: true,
    via_emulator: false,
}];

const GBA_BIOS: &[BiosRequirement] = &[BiosRequirement {
    name: "Game Boy Advance BIOS",
    filename: Some("gba_bios.bin"),
    sizes: &[16384],
    sha256: None,
    region: None,
    required: false,
    via_emulator: false,
}];

const DS_BIOS: &[BiosRequirement] = &[
    BiosRequirement {
        name: "Nintendo DS ARM7 BIOS",
        filename: Some("bios7.bin"),
        sizes: &[16384],
        sha256: None,
        region: None,
        required: false,
        via_emulator: false,
    },
    BiosRequirement {
        name: "Nintendo DS ARM9 BIOS",
        filename: Some("bios9.bin"),
        sizes: &[4096],
        sha256: None,
        region: None,
        required: false,
        via_emulator: false,
    },
    BiosRequirement {
        name: "Nintendo DS firmware",
        filename: Some("firmware.bin"),
        sizes: &[131072, 262144, 524288],
        sha256: None,
        region: None,
        required: false,
        via_emulator: false,
    },
];

// Regional images and SHA-256 values from mednafen.github.io/documentation/psx.html.
const PS1_BIOS: &[BiosRequirement] = &[
    BiosRequirement {
        name: "PlayStation BIOS",
        filename: Some("scph5500.bin"),
        sizes: &[524288],
        sha256: Some("9c0421858e217805f4abe18698afea8d5aa36ff0727eb8484944e00eb5e7eadb"),
        region: Some("japan"),
        required: true,
        via_emulator: false,
    },
    BiosRequirement {
        name: "PlayStation BIOS",
        filename: Some("scph5501.bin"),
        sizes: &[524288],
        sha256: Some("11052b6499e466bbf0a709b1f9cb6834a9418e66680387912451e971cf8a1fef"),
        region: Some("north-america"),
        required: true,
        via_emulator: false,
    },
    BiosRequirement {
        name: "PlayStation BIOS",
        filename: Some("scph5502.bin"),
        sizes: &[524288],
        sha256: Some("1faaa18fa820a0225e488d9f086296b8e6c46df739666093987ff7d8fd352c09"),
        region: Some("europe"),
        required: true,
        via_emulator: false,
    },
];

const PS2_BIOS: &[BiosRequirement] = &[BiosRequirement {
    name: "PlayStation 2 BIOS",
    filename: None,
    sizes: &[4194304],
    sha256: None,
    region: None,
    required: true,
    via_emulator: false,
}];

const PS3_FIRMWARE: &[BiosRequirement] = &[BiosRequirement {
    name: "PlayStation 3 firmware",
    filename: None,
    sizes: &[],
    sha256: None,
    region: None,
    required: true,
    via_emulator: true,
}];

const VITA_FIRMWARE: &[BiosRequirement] = &[BiosRequirement {
    name: "PlayStation Vita firmware",
    filename: None,
    sizes: &[],
    sha256: None,
    region: None,
    required: true,
    via_emulator: true,
}];

const SWITCH_FILES: &[BiosRequirement] = &[BiosRequirement {
    name: "Nintendo Switch system files",
    filename: None,
    sizes: &[],
    sha256: None,
    region: None,
    required: true,
    via_emulator: true,
}];

// Regional images and SHA-256 values from mednafen.github.io/documentation/ss.html.
const SATURN_BIOS: &[BiosRequirement] = &[
    BiosRequirement {
        name: "Saturn BIOS",
        filename: Some("sega_101.bin"),
        sizes: &[],
        sha256: Some("dcfef4b99605f872b6c3b6d05c045385cdea3d1b702906a0ed930df7bcb7deac"),
        region: Some("japan"),
        required: true,
        via_emulator: false,
    },
    BiosRequirement {
        name: "Saturn BIOS",
        filename: Some("mpr-17933.bin"),
        sizes: &[],
        sha256: Some("96e106f740ab448cf89f0dd49dfbac7fe5391cb6bd6e14ad5e3061c13330266f"),
        region: Some("north-america-europe"),
        required: true,
        via_emulator: false,
    },
];

const DREAMCAST_BIOS: &[BiosRequirement] = &[BiosRequirement {
    name: "Dreamcast boot ROM",
    filename: Some("dc_boot.bin"),
    sizes: &[2097152],
    sha256: None,
    region: None,
    required: false,
    via_emulator: false,
}];

// xbased emulates the Xbox kernel itself: no MCPX boot ROM, flash or hard disk image is needed.

pub(crate) const CONSOLES: &[Console] = &[
    Console {
        id: "nes",
        name: "Nintendo Entertainment System",
        manufacturer: "Nintendo",
        year: Some(1983),
        icon: "nes",
        aliases: &["famicom", "nintendo nes", "fc"],
        unique_extensions: &["nes"],
        shared_extensions: &[],
        default_emulator: "retroarch",
        alternatives: &["mesen"],
        legacy_preset: Some("mesen"),
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "fds",
        name: "Famicom Disk System",
        manufacturer: "Nintendo",
        year: Some(1986),
        icon: "fds",
        aliases: &[
            "famicom disk",
            "family computer disk system",
            "famicomdisksystem",
        ],
        unique_extensions: &["fds"],
        shared_extensions: &[],
        default_emulator: "retroarch",
        alternatives: &["mesen"],
        legacy_preset: Some("mesen"),
        bios: FDS_BIOS,
        graphics: PIXEL,
    },
    Console {
        id: "snes",
        name: "Super Nintendo",
        manufacturer: "Nintendo",
        year: Some(1990),
        icon: "snes",
        aliases: &[
            "super nintendo entertainment system",
            "super famicom",
            "sfc",
        ],
        unique_extensions: &["sfc", "smc", "swc", "jma"],
        shared_extensions: &["fig", "zip"],
        default_emulator: "retroarch",
        alternatives: &["snes9x", "mesen"],
        legacy_preset: Some("snes9x"),
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "n64",
        name: "Nintendo 64",
        manufacturer: "Nintendo",
        year: Some(1996),
        icon: "n64",
        aliases: &["nintendo n64"],
        unique_extensions: &["z64", "n64", "v64"],
        shared_extensions: &[],
        default_emulator: "mupen64plus",
        alternatives: &[],
        legacy_preset: Some("mupen64plus"),
        bios: &[],
        graphics: SCALED,
    },
    Console {
        id: "gc",
        name: "Nintendo GameCube",
        manufacturer: "Nintendo",
        year: Some(2001),
        icon: "gc",
        aliases: &["gamecube", "ngc", "gcn"],
        unique_extensions: &["gcm"],
        shared_extensions: &["iso", "gcz", "rvz", "wia", "ciso", "dol", "elf"],
        default_emulator: "dolphin",
        alternatives: &[],
        legacy_preset: Some("dolphin"),
        bios: &[],
        graphics: SCALED_WIDE,
    },
    Console {
        id: "wii",
        name: "Wii",
        manufacturer: "Nintendo",
        year: Some(2006),
        icon: "wii",
        aliases: &["nintendo wii"],
        unique_extensions: &["wbfs"],
        shared_extensions: &["iso", "gcz", "rvz", "wia", "ciso", "dol", "elf", "wad"],
        default_emulator: "dolphin",
        alternatives: &[],
        legacy_preset: Some("dolphin"),
        bios: &[],
        graphics: SCALED_WIDE,
    },
    Console {
        id: "wiiu",
        name: "Wii U",
        manufacturer: "Nintendo",
        year: Some(2012),
        icon: "wiiu",
        aliases: &["nintendo wii u", "cafe"],
        unique_extensions: &["rpx", "wua", "wud", "wux"],
        shared_extensions: &["wuhb"],
        default_emulator: "cemu",
        alternatives: &[],
        legacy_preset: Some("cemu"),
        bios: &[],
        graphics: SCALED_WIDE,
    },
    Console {
        id: "gb",
        name: "Game Boy",
        manufacturer: "Nintendo",
        year: Some(1989),
        icon: "gb",
        aliases: &["nintendo game boy", "game boy dmg"],
        unique_extensions: &["gb"],
        shared_extensions: &[],
        default_emulator: "retroarch",
        alternatives: &["mgba"],
        legacy_preset: Some("mgba"),
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "gbc",
        name: "Game Boy Color",
        manufacturer: "Nintendo",
        year: Some(1998),
        icon: "gbc",
        aliases: &["nintendo game boy color", "game boy colour", "cgb"],
        unique_extensions: &["gbc"],
        shared_extensions: &[],
        default_emulator: "retroarch",
        alternatives: &["mgba"],
        legacy_preset: Some("mgba"),
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "gba",
        name: "Game Boy Advance",
        manufacturer: "Nintendo",
        year: Some(2001),
        icon: "gba",
        aliases: &["nintendo game boy advance"],
        unique_extensions: &["gba"],
        shared_extensions: &[],
        default_emulator: "retroarch",
        alternatives: &["mgba"],
        legacy_preset: Some("mgba"),
        bios: GBA_BIOS,
        graphics: PIXEL,
    },
    Console {
        id: "nds",
        name: "Nintendo DS",
        manufacturer: "Nintendo",
        year: Some(2004),
        icon: "nds",
        aliases: &["ds", "nintendo nds"],
        unique_extensions: &["nds"],
        shared_extensions: &[],
        default_emulator: "retroarch",
        alternatives: &["melonds"],
        legacy_preset: Some("melonds"),
        bios: DS_BIOS,
        graphics: SCALED,
    },
    Console {
        id: "3ds",
        name: "Nintendo 3DS",
        manufacturer: "Nintendo",
        year: Some(2011),
        icon: "3ds",
        aliases: &["n3ds", "nintendo 2ds", "2ds"],
        unique_extensions: &[
            "3ds", "3dsx", "cci", "cxi", "cia", "z3dsx", "zcci", "zcxi", "zcia",
        ],
        shared_extensions: &["app"],
        default_emulator: "azahar",
        alternatives: &[],
        legacy_preset: Some("azahar"),
        bios: &[],
        graphics: SCALED,
    },
    Console {
        id: "switch",
        name: "Nintendo Switch",
        manufacturer: "Nintendo",
        year: Some(2017),
        icon: "switch",
        aliases: &["nswitch", "nx"],
        unique_extensions: &["xci", "xcz", "nsp", "nsz", "nro"],
        shared_extensions: &[],
        default_emulator: "eden",
        alternatives: &[],
        // Andrea: Switch games found in his folder are imported and started with Eden like every other console.
        legacy_preset: Some("eden"),
        bios: SWITCH_FILES,
        graphics: SCALED_WIDE,
    },
    Console {
        id: "ps1",
        name: "PlayStation",
        manufacturer: "Sony",
        year: Some(1994),
        icon: "ps1",
        aliases: &[
            "psx",
            "psone",
            "playstation 1",
            "sony playstation",
            "sony playstation 1",
        ],
        unique_extensions: &[],
        shared_extensions: &[
            "cue", "chd", "pbp", "iso", "img", "bin", "ccd", "mds", "m3u", "m3u8",
        ],
        default_emulator: "mednafen",
        alternatives: &["duckstation"],
        legacy_preset: Some("duckstation"),
        bios: PS1_BIOS,
        graphics: PIXEL,
    },
    Console {
        id: "ps2",
        name: "PlayStation 2",
        manufacturer: "Sony",
        year: Some(2000),
        icon: "ps2",
        aliases: &["sony playstation 2"],
        unique_extensions: &[],
        // PS2 games pressed on CD (Rez, Marvel vs. Capcom 2) are dumped as .cue + .bin; PCSX2 opens the .cue.
        shared_extensions: &["iso", "chd", "cso", "bin", "cue", "img", "mdf", "nrg", "gz"],
        default_emulator: "pcsx2",
        alternatives: &[],
        legacy_preset: Some("pcsx2"),
        bios: PS2_BIOS,
        graphics: SCALED_WIDE,
    },
    Console {
        id: "ps3",
        name: "PlayStation 3",
        manufacturer: "Sony",
        year: Some(2006),
        icon: "ps3",
        aliases: &["sony playstation 3"],
        unique_extensions: &[],
        shared_extensions: &[],
        default_emulator: "rpcs3",
        alternatives: &[],
        legacy_preset: Some("rpcs3"),
        bios: PS3_FIRMWARE,
        graphics: SCALED_WIDE,
    },
    Console {
        id: "psp",
        name: "PlayStation Portable",
        manufacturer: "Sony",
        year: Some(2004),
        icon: "psp",
        aliases: &["sony psp", "sony playstation portable"],
        unique_extensions: &[],
        shared_extensions: &["iso", "cso", "chd", "pbp"],
        default_emulator: "ppsspp",
        alternatives: &[],
        legacy_preset: Some("ppsspp"),
        bios: &[],
        graphics: SCALED_WIDE,
    },
    Console {
        id: "vita",
        name: "PlayStation Vita",
        manufacturer: "Sony",
        year: Some(2011),
        icon: "vita",
        aliases: &["psvita", "psv", "sony playstation vita"],
        unique_extensions: &["vpk"],
        shared_extensions: &[],
        default_emulator: "vita3k",
        alternatives: &[],
        legacy_preset: Some("vita3k"),
        bios: VITA_FIRMWARE,
        graphics: SCALED_WIDE,
    },
    Console {
        id: "master-system",
        name: "Master System",
        manufacturer: "Sega",
        year: Some(1986),
        icon: "master-system",
        aliases: &["sms", "sega master system", "segamarkiii", "mark3"],
        unique_extensions: &["sms"],
        shared_extensions: &[],
        default_emulator: "retroarch",
        alternatives: &[],
        legacy_preset: None,
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "mega-drive",
        name: "Mega Drive",
        manufacturer: "Sega",
        year: Some(1988),
        icon: "mega-drive",
        aliases: &[
            "genesis",
            "sega genesis",
            "sega mega drive",
            "md",
            "megadrivegenesis",
        ],
        unique_extensions: &["gen", "mdx"],
        shared_extensions: &["md", "smd", "bin"],
        default_emulator: "retroarch",
        alternatives: &[],
        legacy_preset: None,
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "saturn",
        name: "Sega Saturn",
        manufacturer: "Sega",
        year: Some(1994),
        icon: "saturn",
        aliases: &["ss", "segasaturnjp"],
        unique_extensions: &[],
        shared_extensions: &["cue", "chd", "ccd", "iso", "bin", "m3u", "m3u8"],
        default_emulator: "mednafen",
        alternatives: &[],
        // Saturn games are imported and started with Mednafen, like every other console's.
        legacy_preset: Some("mednafen"),
        bios: SATURN_BIOS,
        graphics: PIXEL,
    },
    Console {
        id: "dreamcast",
        name: "Dreamcast",
        manufacturer: "Sega",
        year: Some(1998),
        icon: "dreamcast",
        aliases: &["dc", "sega dreamcast"],
        unique_extensions: &["gdi"],
        shared_extensions: &["chd", "cdi", "cue", "m3u", "m3u8"],
        default_emulator: "flycast",
        alternatives: &[],
        legacy_preset: Some("flycast"),
        bios: DREAMCAST_BIOS,
        graphics: SCALED_WIDE,
    },
    Console {
        id: "xbox",
        name: "Xbox",
        manufacturer: "Microsoft",
        year: Some(2001),
        icon: "xbox",
        aliases: &["xbox original", "original xbox", "microsoft xbox"],
        unique_extensions: &["xiso"],
        shared_extensions: &["iso", "chd"],
        default_emulator: "xbased",
        alternatives: &[],
        legacy_preset: Some("xbased"),
        bios: &[],
        graphics: SCALED_WIDE,
    },
    Console {
        id: "xbox360",
        name: "Xbox 360",
        manufacturer: "Microsoft",
        year: Some(2005),
        icon: "xbox360",
        aliases: &["microsoft xbox 360", "x360"],
        unique_extensions: &["xex"],
        shared_extensions: &["iso"],
        default_emulator: "xenia-canary",
        alternatives: &["xenia"],
        legacy_preset: Some("xenia"),
        bios: &[],
        graphics: SCALED_WIDE,
    },
    Console {
        id: "sega-cd",
        name: "SEGA CD",
        manufacturer: "Sega",
        year: Some(1991),
        icon: "sega-cd",
        aliases: &["Mega-CD", "SEGA Mega CD"],
        unique_extensions: &[],
        shared_extensions: &["chd", "cue"],
        default_emulator: "retroarch",
        alternatives: &[],
        legacy_preset: None,
        bios: &[
            BiosRequirement { name: "Sega CD BIOS (Europe)", filename: Some("bios_CD_E.bin"),
                sizes: &[131072], sha256: None, region: Some("europe"), required: true, via_emulator: false },
            BiosRequirement { name: "Sega CD BIOS (North America)", filename: Some("bios_CD_U.bin"),
                sizes: &[131072], sha256: None, region: Some("north-america"), required: true, via_emulator: false },
            BiosRequirement { name: "Sega CD BIOS (Japan)", filename: Some("bios_CD_J.bin"),
                sizes: &[131072], sha256: None, region: Some("japan"), required: true, via_emulator: false },
        ],
        graphics: PIXEL,
    },
    Console {
        id: "fbneo",
        name: "Arcade (FinalBurn Neo)",
        manufacturer: "FinalBurn",
        year: None,
        icon: "fbneo",
        aliases: &["FinalBurn Neo", "FB Neo Arcade"],
        unique_extensions: &[],
        shared_extensions: &["zip", "7z"],
        default_emulator: "retroarch",
        alternatives: &[],
        legacy_preset: None,
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "dos",
        name: "MS-DOS",
        manufacturer: "Microsoft",
        year: Some(1981),
        icon: "dos",
        aliases: &["pc", "DOSBox", "DOSBox Pure"],
        unique_extensions: &["dosz"],
        shared_extensions: &["zip"],
        default_emulator: "retroarch",
        alternatives: &[],
        legacy_preset: None,
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "scummvm",
        name: "ScummVM",
        manufacturer: "ScummVM",
        year: Some(2001),
        icon: "scummvm",
        aliases: &[],
        unique_extensions: &["scummvm"],
        shared_extensions: &[],
        default_emulator: "retroarch",
        alternatives: &[],
        legacy_preset: None,
        bios: &[],
        graphics: PIXEL,
    },
    Console {
        id: "arcade",
        name: "Arcade",
        manufacturer: "Multiple manufacturers",
        year: None,
        icon: "arcade",
        aliases: &["mame"],
        unique_extensions: &[],
        shared_extensions: &["zip", "7z"],
        default_emulator: "mame",
        alternatives: &[],
        legacy_preset: Some("mame"),
        bios: &[],
        graphics: PIXEL,
    },
];

pub(crate) fn normalize_console_name(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

fn find_console_by_alias<'a>(consoles: &'a [Console], name: &str) -> Option<&'a Console> {
    let key = normalize_console_name(name);
    if key.is_empty() {
        return None;
    }
    let matches = |alias: &str| {
        alias
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|byte| byte.to_ascii_lowercase())
            .eq(key.bytes())
    };
    consoles.iter().find(|entry| {
        matches(entry.id) || matches(entry.name) || entry.aliases.iter().any(|alias| matches(alias))
    })
}

pub(crate) fn console_by_alias(name: &str) -> Option<&'static Console> {
    find_console_by_alias(CONSOLES, name)
}

pub(crate) fn console_by_id(id: &str) -> Option<&'static Console> {
    CONSOLES.iter().find(|entry| entry.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_console_can_be_added_as_one_data_entry() {
        let catalog = [Console {
            id: "fixture-system",
            name: "Fixture System",
            manufacturer: "Fixture",
            year: None,
            icon: "fixture-system",
            aliases: &["test-system", "Fixture 2000"],
            unique_extensions: &["fixture"],
            shared_extensions: &["bin"],
            default_emulator: "fixture-emulator",
            alternatives: &[],
            legacy_preset: None,
            bios: &[],
            graphics: PIXEL,
        }];
        assert_eq!(
            find_console_by_alias(&catalog, "fixture_2000").unwrap().id,
            "fixture-system"
        );
        assert_eq!(
            find_console_by_alias(&catalog, "TEST system")
                .unwrap()
                .unique_extensions,
            ["fixture"]
        );
        assert!(find_console_by_alias(&catalog, "unknown").is_none());
    }

    #[test]
    fn catalog_lookups_keep_legacy_ids_and_format_confidence() {
        use std::collections::{HashMap, HashSet};

        let mut aliases = HashMap::new();
        let mut unique = HashSet::new();
        for item in CONSOLES {
            assert_eq!(console_by_id(item.id).unwrap().id, item.id);
            for alias in [item.id, item.name]
                .into_iter()
                .chain(item.aliases.iter().copied())
            {
                let normalized = normalize_console_name(alias);
                assert!(!normalized.is_empty());
                if let Some(other) = aliases.insert(normalized, item.id) {
                    assert_eq!(
                        item.id, other,
                        "alias {alias} would match multiple consoles"
                    );
                }
            }
            for extension in item.unique_extensions {
                assert!(
                    unique.insert(*extension),
                    "{extension} belongs to two consoles"
                );
                assert!(
                    !CONSOLES
                        .iter()
                        .any(|other| other.shared_extensions.contains(extension)),
                    "{extension} needs contextual classification"
                );
            }
            for bios in item.bios.iter().filter(|bios| bios.sha256.is_some()) {
                let digest = bios.sha256.unwrap();
                assert_eq!(digest.len(), 64);
                assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
                assert!(bios.filename.is_some());
            }
        }

        assert_eq!(console_by_alias("Nintendo GAME-CUBE").unwrap().id, "gc");
        assert_eq!(console_by_alias("PSX").unwrap().id, "ps1");
        assert_eq!(console_by_alias("Genesis").unwrap().id, "mega-drive");
        assert_eq!(console_by_alias("SMS").unwrap().id, "master-system");
        assert_eq!(console_by_alias("Wii-U").unwrap().id, "wiiu");
        assert!(console_by_alias("__").is_none());
        assert_eq!(
            console_by_id("ps1").unwrap().legacy_preset,
            Some("duckstation")
        );
        assert_eq!(console_by_id("gb").unwrap().default_emulator, "retroarch");
        assert_eq!(console_by_id("gb").unwrap().legacy_preset, Some("mgba"));
        assert_eq!(console_by_id("vita").unwrap().legacy_preset, Some("vita3k"));
        assert_eq!(console_by_id("switch").unwrap().legacy_preset, Some("eden"));
        assert_eq!(console_by_id("saturn").unwrap().legacy_preset, Some("mednafen"));

        for extension in ["iso", "bin", "cue", "chd", "zip", "7z"] {
            assert!(!unique.contains(extension));
        }
    }

    #[test]
    fn catalog_uses_the_ipc_field_names() {
        let item = serde_json::to_value(console_by_id("gba").unwrap()).unwrap();
        assert_eq!(item["defaultEmulator"], "retroarch");
        assert_eq!(item["legacyPreset"], "mgba");
        assert_eq!(item["uniqueExtensions"][0], "gba");
        assert_eq!(item["graphics"]["internalResolution"], false);
        assert_eq!(item["bios"][0]["filename"], "gba_bios.bin");
        assert!(item["bios"][0]["sha256"].is_null());
    }
}
