<div align="center">
<picture><source media="(prefers-color-scheme: light)" srcset="docs/readme/logo-light.svg"><img src="docs/readme/logo-dark.svg" width="240" alt="Aster"></picture>
<br><br>
<a href="https://github.com/LoZazaMastro/Aster/releases/latest/download/Aster-Setup.exe"><img src="docs/readme/button-download.png" height="30" alt="Download for Windows"></a>&nbsp;<a href="https://ko-fi.com/lozazamastro"><img src="docs/readme/button-kofi.png" height="30" alt="Support on Ko-fi"></a>
</div>

<br>

<img src="docs/readme/aster.svg" width="100%" alt="Aster. The console your PC was hiding.">

<br>

## Overview

Aster is a Windows application for browsing and playing PC and emulated games with a controller. Its interface is designed for TVs and includes a game library, a window manager and a Control Center for use during gameplay.

## Installation

Download [Aster-Setup.exe](https://github.com/LoZazaMastro/Aster/releases/latest/download/Aster-Setup.exe) and open it.

The installer is currently unsigned. Windows may display a security warning when you open it.

## Game library

Aster brings together games from Steam, Xbox, Epic Games, GOG, Amazon, EA, Ubisoft and Battle.net. Depending on the store, you can also browse games you own but haven't installed and start a download from the library. You can browse the Game Pass catalog separately.

Covers, banners, backgrounds, logos and icons are available from SteamGridDB and supported stores.

### Game details

The game details page combines information about a title with your activity and installation details. Available information varies by game and source.

- **Game information** — description, developer, publisher, release date, genres, and critic and user ratings.
- **Media** — trailers, screenshots and game themes.
- **Activity** — playtime, last session, and locked and unlocked achievements.
- **Installation** — installation status, file location and disk usage.

Aster retrieves metadata from Steam, IGDB, GOG, Epic Games, Xbox, PlayStation, Nintendo eShop, LaunchBox, IGN and Wikipedia. Where available, Aster can play a short audio clip when you launch a game, with support for 5.1 and 7.1 surround sound.

## Gaming Mode

Enable **Settings → Gaming Mode** to start Aster in place of the Windows desktop when you sign in. You can switch to Desktop Mode from the Control Center or disable Gaming Mode in Settings.

To open the Windows desktop at sign-in, hold **Esc** or **Shift**. If Aster stops responding, hold **Ctrl+Alt+Shift+D** to return to the desktop. Windows also loads the desktop if Aster fails to start.

### Window management and rendering

Games that already run in full screen use direct rendering. For compatible windowed games and launchers, Aster's compositor can display the window in full screen while preserving its aspect ratio. You can disable the compositor for individual games if you encounter compatibility issues.

During launch, Aster keeps intermediate store and updater windows in the background until the game or its launcher is ready. If the game loses focus and no other window is active, Aster attempts to bring it back to the foreground.

Aster's approach to window management draws on [gamescope](https://github.com/ValveSoftware/gamescope).

### Performance

Aster uses a Rust backend and the Windows WebView2 runtime. It resizes covers and backgrounds locally before displaying them and reduces its memory use while a game is running.

## Controller shortcuts

| Action | Controller | Keyboard |
| --- | --- | --- |
| Open the Control Center | Press **Home** | **Tab** |
| Open the window manager | Hold **Home** | **Ctrl+Alt+P** |

The **Control Center** shows session duration, achievements, downloads and recent games. You can expand individual widgets to access music, Discord, news and weather while a game is running.

The **window manager** displays live previews of open games and applications using Windows thumbnails. Select a window to switch to it or close it directly from the preview.

## Emulation

Select the folders containing your games, including existing EmuDeck folders. Aster scans them for supported formats, adds recognized games to the library and retrieves cover art.

Guided setup can download and configure supported emulators. If a system requires additional files, Aster lists the missing files and their expected locations.

### Supported systems

- **Nintendo home consoles** — Nintendo Entertainment System (NES), Famicom Disk System, Super Nintendo Entertainment System (SNES), Nintendo 64, GameCube, Wii, Wii U and Nintendo Switch.
- **Nintendo handhelds** — Game Boy, Game Boy Color, Game Boy Advance, Nintendo DS and Nintendo 3DS.
- **Sony** — PlayStation, PlayStation 2, PlayStation 3, PlayStation Portable (PSP) and PlayStation Vita.
- **Sega** — Master System, Mega Drive (Genesis), Saturn and Dreamcast.
- **Microsoft** — Xbox and Xbox 360.
- **Arcade** — MAME.

### Game settings and enhancements

Depending on the game and emulator, you can adjust graphics settings, install texture packs, enable cheats and apply widescreen or 60 FPS patches. Aster can also retrieve PlayStation 2 widescreen patches from the PCSX2 community.

RetroAchievements integration tracks achievement progress for supported games.

## Music

- **Local files** — Add folders containing FLAC, MP3, AAC, M4A, OGG or WAV files.
- **Spotify** — Browse playlists, albums and tracks from the Control Center. Aster appears as a playback device and works without the Spotify desktop application. Spotify Premium is required.

## News

Choose a country, topics and publications to customize your feed. You can browse headlines and read articles with the controller inside Aster when the publisher provides the full text.

## Discord

Open the Discord widget in the Control Center to see which friends are online and manage voice calls. You can answer an incoming call with the controller while playing.

## Stremio

Browse films and series, view title details and select a stream to play in Aster. The built-in player includes audio track selection and subtitle settings.

<br>

<div align="center">
<a href="https://github.com/LoZazaMastro/Aster/releases/latest/download/Aster-Setup.exe"><img src="docs/readme/button-download.png" height="30" alt="Download for Windows"></a>&nbsp;<a href="https://ko-fi.com/lozazamastro"><img src="docs/readme/button-kofi.png" height="30" alt="Support on Ko-fi"></a>
</div>

<br>

<sub>

Thanks to [Mantel](https://github.com/jarto666/mantel) by jarto666 and to [Playhub](https://github.com/LoZazaMastro/Playhub). Everything else Aster builds on is listed in [CREDITS.md](CREDITS.md). Released under [GPL-3.0-or-later](LICENSE). [RetroBIOS](https://github.com/Abdess/retrobios) is an independent project, not affiliated with Aster. Aster is not affiliated with Valve, Microsoft, Epic Games, Amazon, Electronic Arts, Ubisoft, Blizzard, GOG, Sony or Nintendo; their names belong to their owners.

</sub>
