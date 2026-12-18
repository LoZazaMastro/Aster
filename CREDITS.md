# Credits

Aster is designed and developed by [LoZazaMastro](https://github.com/LoZazaMastro).

## Acknowledgments

Aster is a modified fork of [Mantel](https://github.com/jarto666/mantel) by [jarto666](https://github.com/jarto666) and contributors. The derived code is distributed under the included GPL-3.0-or-later license.

Aster's handling of game windows in Gaming Mode (focus, fullscreen, overlays) follows the behaviour of [Gamescope](https://github.com/ValveSoftware/gamescope) by Valve (BSD-2-Clause), reimplemented for Windows. No Gamescope code is included.

Parts of Aster come from [Playhub](https://github.com/LoZazaMastro/Playhub) and its plugins, by LoZazaMastro and contributors. Each original project keeps its own license.

## Features and assets

- **Music** and **Cinema** build on [Now Playing](https://github.com/LoZazaMastro/Now-Playing) and [Stremio Plus](https://github.com/LoZazaMastro/Stremio-Plus) for PS5, by LoZazaMastro. The full-screen Music effects reuse the Now Playing formulas (MIT).
- Background music follows the idea of ThemeDeck for Windows, by BrenticusMaximus and LoZazaMastro. «Luce quieta» is the original track that ships with Aster.
- The Gaming Mode launch screen reuses the Playhub animation and its custom logos. News reuses the layout and source catalog of the News plugin by LoZazaMastro.
- The six notification themes come from Playhub Notifications by LoZazaMastro, with motion contributions from Achievements by JokerVerse. Both MIT licenses ship with Aster.
- Discord call handling is inspired by [Steamcord](https://github.com/Necrosiak/Steamcord) by Necrosiak and contributors.
- The personal sections of the Spotify home use the read contract documented by [Spotifast](https://github.com/crmne/spotifast), © 2026 Carmine Paolino (MIT).

## Libraries

| Component | Author | License |
|---|---|---|
| [SDL3](https://github.com/libsdl-org/SDL) | Sam Lantinga and contributors | zlib |
| [librqbit](https://github.com/ikatson/rqbit) | Igor Katson | Apache-2.0 |
| [librespot](https://github.com/librespot-org/librespot) | Librespot Org | MIT |
| [Lofty](https://github.com/Serial-ATA/lofty-rs) | Serial-ATA and contributors | MIT or Apache-2.0 |
| [wasapi-rs](https://github.com/HEnquist/wasapi-rs) | Henrik Enquist | MIT |
| [Symphonia](https://github.com/pdeljanov/Symphonia) | Philip Deljanov and contributors | MPL-2.0 |
| [sevenz-rust2](https://github.com/hasenbanck/sevenz-rust) | sevenz-rust2 contributors | Apache-2.0 |
| [chd](https://github.com/SnowflakePowered/chd-rs) 0.4.0 | Ronny Chan and contributors | BSD-3-Clause |
| [tauri-plugin-libmpv](https://github.com/nini22P/tauri-plugin-libmpv) | nini22P | MPL-2.0 |
| [three.js](https://threejs.org/) | three.js authors | MIT |
| audible-visuals (Flower and Circle formulas) | audible-visuals authors | Apache-2.0 |
| [Kodi bitstream reader](https://github.com/xbmc/xbmc/tree/a3a448d26b8d560a65655dab2cd122994dc4e146/xbmc/utils) 21.3 | Team Kodi | GPL-2.0-or-later |
| [marked](https://github.com/markedjs/marked) | Christopher Jeffrey and contributors | MIT |
| [Motion](https://motion.dev/) | Matt Perry | MIT |
| [Zustand](https://github.com/pmndrs/zustand) | Paul Henschel | MIT |
| [QRCode Generator](https://github.com/kazuhikoarase/qrcode-generator) | Kazuhiko Arase | MIT |
| [LiteDB](https://github.com/litedb-org/LiteDB) 4.1.4 | LiteDB contributors | MIT |
| [UplayLibrary](https://github.com/JosefNemec/PlayniteExtensions) (Playnite Ubisoft Connect plugin 2.11) | Josef Nemec and contributors | MIT |
| YamlDotNet · protobuf-net · .NET runtime libraries | their authors | MIT · Apache-2.0 · MIT |

Aster is built with [Tauri](https://tauri.app/), [React](https://react.dev/) and [Rust](https://www.rust-lang.org/).

## Bundled software

Distributed with Aster unmodified, except Cemu, under their own licenses. Versions, checksums and the corresponding source are in the notices installed with Aster.

| Program | Author | License | Used for |
|---|---|---|---|
| [FFmpeg](https://ffmpeg.org/) 9.1, [gyan.dev](https://www.gyan.dev/ffmpeg/builds/) build | FFmpeg developers | GPL-3.0 | Audio and video conversion |
| [yt-dlp](https://github.com/yt-dlp/yt-dlp) | yt-dlp contributors | GPL-3.0-or-later (Windows build) | Game themes |
| [QuickJS-NG](https://github.com/quickjs-ng/quickjs) 0.18.0 | QuickJS-NG contributors | MIT | Game themes |
| [mpv](https://mpv.io/) (libmpv, [zhongfly](https://github.com/zhongfly/mpv-winbuild) LGPL build) | mpv contributors | LGPL-2.1-or-later | Video player |
| [libmpv-wrapper](https://github.com/nini22P/libmpv-wrapper) 0.1.1 | nini22P | see project | Video player |
| [7-Zip](https://www.7-zip.org/) 26.06 | Igor Pavlov | LGPL-2.1 with the unRAR restriction | RAR texture packs |
| [Cemu](https://github.com/cemu-project/Cemu) 2.6, Aster build with a TV-frame marker | Team Cemu and contributors | MPL-2.0 | Wii U emulation |

Team Cemu does not publish or support Aster's Cemu build. The patch is included with it.

## Downloadable components

Downloaded from their official sources when a feature needs them, and checked against a fixed checksum.

- [SoundVolumeCommandLine](https://www.nirsoft.net/utils/sound_volume_command_line.html) by Nir Sofer (NirSoft freeware), for spatial audio settings.
- [Xenia Canary game-patches](https://github.com/xenia-canary/game-patches), for Xbox 360 games.
- The empty Xbox hard disk image from the [xemu project](https://github.com/xemu-project/xemu-dashboard).

## Integrations

Not distributed with Aster. Each keeps its own license.

- [Nile](https://github.com/imLinguin/nile) by imLinguin and contributors (GPL-3.0). Aster reads the Amazon Games account files that earlier versions saved through Nile.
- [AMD ADLX](https://gpuopen.com/adlx/) by Advanced Micro Devices, for display settings on AMD graphics cards. The ADLX license is installed with Aster.
- [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/), which draws Aster's window. The installer gets it from Microsoft when it is missing.

## Emulation

- [RetroAchievements](https://retroachievements.org/) achievements for supported games.
- Console artwork from the [Libretro assets](https://github.com/libretro/retroarch-assets) (CC BY 4.0).
- Emulator logos come from the official projects and identify each emulator. Sources and attributions are in [Emulator-Marks.txt](public/licenses/Emulator-Marks.txt) and [Emulation-Console-Marks.txt](public/licenses/Emulation-Console-Marks.txt).

[RetroBIOS](https://github.com/Abdess/retrobios) is an independent project, not affiliated with Aster.

## Icons, fonts and data

- [Tabler Icons](https://tabler.io/icons) by Paweł Kuna and contributors (MIT), in Settings and Shortcuts.
- [Input Prompts 1.5A](https://kenney.nl/assets/input-prompts) by Kenney (CC0) for the Xbox and PlayStation button glyphs; the PlayStation button mark from [Simple Icons](https://simpleicons.org/) (CC0).
- [Google Sans Flex and Google Sans](https://fonts.google.com/) by Google (OFL-1.1), through Fontsource.
- [Noto Color Emoji](https://github.com/googlefonts/noto-emoji) flags by Google (OFL-1.1).
- Weather from [Open-Meteo](https://open-meteo.com/) (CC BY 4.0).
- Artist portraits from [Deezer](https://www.deezer.com/) and [Wikimedia Commons](https://commons.wikimedia.org/); biographies link to Wikipedia or Wikidata through [MusicBrainz](https://musicbrainz.org/).
- The [RPCS3](https://github.com/RPCS3/rpcs3) and [RetroAchievements](https://github.com/RetroAchievements/RAWeb) marks identify their integrations and keep their own licenses.

## Trademarks

Windows, Xbox, PlayStation, Steam, Epic Games, GOG, Ubisoft, Amazon, Spotify, Discord, Stremio and every game name and logo belong to their owners. Aster is not affiliated with or endorsed by any of them.
