import { useLayoutEffect, useRef, type CSSProperties, type ReactNode, type RefObject } from "react";
import { t } from "../i18n";
import { AsterIcon } from "../ui";
import { hasSettingsShortcut, SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { ModeIcon, WeatherLocationIcon } from "./AsterIcon";
import { hasSettingsServiceIcon, SettingsServiceIcon } from "./SettingsServiceIcons";
import { NOTIFICATION_CATEGORIES, NOTIFICATION_LABELS } from "../notifications";

const help: Record<string, readonly [string, string]> = {
  tabs: ["apps", "Choose which sections appear in the navigation menu and in what order."],
  "game-counts": ["books", "Show the number of games in collection sections and store filters."],
  "dim-uninstalled": ["dim", "Darken the covers of games you own but have not installed, so the ones ready to play stand out."],
  "cover-shape": ["portrait", "One choice for PC and emulated games. Square shows every game the same way, so the rows line up. Vertical / Original shows PC games with their tall store box, and emulated games with the box of their console as it was sold, from LaunchBox: wider for Nintendo 64, shorter for PlayStation 3. In a game's Properties the cover is always square."],
  "emulation-cover-shape": ["portrait", "Original box keeps each console's own box shape, as LaunchBox has it: shorter for PS3, wider for Nintendo 64. Square shows every game the same way."],
  "details-cover": ["coverDetails", "Add the cover to the game’s detail page."],
  "time-format": ["clock", "Choose how the clock displays hours."],
  "show-date": ["calendar", "Display the date next to the clock in the top bar."],
  "date-format": ["calendar", "Choose the order of day, month and year."],
  ambient: ["screensaver", "Show the screensaver when Aster is idle."],
  "ambient-delay": ["clock", "How long Aster waits, with nothing pressed, before the screensaver shows."],
  rescan: ["libraryRefresh", "Refresh the list of games installed on this PC."],
  "emu-auto-": ["emulator", "Include {name} when Aster searches for installed emulators and ROM folders."],
  add: ["addGame", "Choose a program or shortcut and add it to your library."],
  "linked-folders": ["collection", "Add or remove games automatically when files in a linked folder change."],
  "hidden-games": ["hidden", "Review hidden games and bring them back to your library."],
  "installed-games": ["collection", "See how much space your installed games take on each drive and uninstall the ones you no longer need."],
  "artwork-sources": ["photo", "Customize your games with community covers, backgrounds, logos and icons."],
  "refresh-vertical-covers": ["portraitSearch", "Find portrait artwork for games that lack a vertical cover."],
  "refresh-square-covers": ["photoSearch", "Search IGN for missing square covers. For emulated games try SteamGridDB next, then iiDB Box Art."],
  "missing-logos": ["typography", "Download logos from SteamGridDB for games without one."],
  "missing-backgrounds": ["panorama", "Find backgrounds for games that lack one or currently show only a screenshot."],
  "launch-backgrounds": ["picture-in-picture", "Find launch screen backgrounds and place the logo automatically. Your custom backgrounds stay in place."],
  "cover-store": ["storeBadge", "Identify each store, and Game Pass titles, with a small mark on the cover."],
  "cover-favorite": ["favorite", "Mark favorites on their game covers."],
  "cover-game-pass": ["gamepad", "Identify Game Pass titles on their covers."],
  gamepass: ["gamepad", "Turn this on if your Microsoft account has PC Game Pass or Game Pass Ultimate: its PC games get a collection of their own and install from Aster. Aster checks it by itself when you connect Xbox."],
  emulators: ["emulator", "Set up emulators, link ROM folders, and check installation prerequisites."],
  "retro-achievements": ["activity", "Connect RetroAchievements for supported emulated games."],
  "rpcs3-trophies": ["activity", "Read PlayStation 3 trophies from the RPCS3 trophy folder."],
  "game-themes-ytdlp": ["download","If streaming or downloading keeps failing, update yt-dlp in Settings → Game themes."],
  "game-themes-stream": ["music", "Find missing themes on YouTube. Keep a local copy if streaming fails."],
  "game-themes-unlink": ["trash", "Remove the themes found by Find and apply that play from YouTube without being downloaded. Downloaded themes and your own audio files are kept."],
  "game-themes-auto": ["download", "When a game finishes installing, Aster finds its theme on YouTube and saves the audio to this PC. It happens in the background, and games that already have a downloaded theme are left as they are."],
  "game-themes-download": ["download", "Search YouTube for missing themes and save the audio to this PC."],
  "game-soundbites-download": ["download", "Download missing iiDB soundbites"],
  "game-themes-delete": ["trash", "Delete theme tracks downloaded by Aster. Soundbites, local audio and streaming themes are kept."],
  "game-soundbites-delete": ["trash", "Delete the launch soundbites downloaded from iiDB. Game themes and imported soundbites are kept."],
  "game-theme-home": ["music", "Play the theme of the selected game while you browse the Home. Details pages keep playing it."],
  "game-theme-volume": ["systemVolume", "Set the overall volume for game themes."],
  "game-theme-mix": ["audioOutput", "Expand local and downloaded stereo themes to 5.1 or 7.1 on compatible outputs."],
  "game-theme-normalize": ["audioWave", "Reduce volume differences between local and downloaded themes."],
  "music-folder": ["folderMusic", "Choose the folders that make up the local music library."],
  "music-refresh": ["libraryRefresh", "Update the music library from the linked folders."],
  "music-upmix": ["audioOutput", "Expand local stereo tracks to 5.1 or 7.1 on compatible outputs."],
  "spotify-quality": ["audioWave", "Choose the streaming quality for Spotify Connect on this device."],
  seek: ["seek", "How far the video jumps when you press left or right during playback."],
  "shoulder-seek": ["shoulderSeek", "Choose how far to jump to skip an intro or a scene."],
  "cinema-folder": ["download", "Where Aster saves the films and episodes you download from Stremio."],
  "audio-output": ["audioOutput", "Choose which device plays system audio."],
  "spatial-audio": ["audioWave", "Choose the Windows spatial audio format for the current output."],
  "system-output-volume": ["systemVolume", "Adjust system playback volume."],
  "aster-audio-control": ["audioOutput", "Keeps the audio output shared so you can hear Aster's music, notifications and Control Center sounds while playing."],
  "audio-input": ["micInput", "Choose the microphone used by Windows."],
  "system-microphone-volume": ["micLevel", "Adjust the selected microphone level."],
  speakers: ["audio", "Play a test signal on each speaker or on the whole layout."],
  sounds: ["interfaceSounds", "Play feedback sounds when navigating and selecting controls."],
  "interface-sounds-volume": ["systemVolume", "Adjust the volume of interface sounds."],
  "interface-music": ["music", "Play background music while browsing Aster."],
  "background-music-volume": ["systemVolume", "Adjust the volume of background music."],
  "background-music-track": ["folderMusic", "Choose an audio file to play as background music."],
  "background-music-surround": ["audioOutput", "Expand stereo background music on compatible 7.1 outputs."],
  "launch-soundbite-volume": ["audioWave", "Adjust the volume of soundbites when games open."],
  "background-music-start": ["seek", "Choose the starting point of the selected track."],
  "background-music-restore": ["music", "Restore Aster’s built-in background track."],
  "amd:rsr": ["video", "Upscale games rendered below your display’s native resolution."],
  "amd:rsr_sharpness": ["video", "Adjust how sharp the upscaled image looks when Radeon Super Resolution is active."],
  "amd:afmf": ["refreshRate", "Generate intermediate frames to make movement look smoother in supported games."],
  "amd:antilag": ["gamepad", "Reduce the delay between your input and the action appearing on screen."],
  "amd:boost": ["video", "Dynamically lower rendering resolution during fast movement in supported games to improve performance."],
  "amd:boost_resolution": ["video", "Set the lowest percentage of the original resolution that Radeon Boost can use."],
  "amd:enhanced_sync": ["refreshRate", "Reduce screen tearing when the game’s frame rate exceeds the display’s refresh rate."],
  "amd:chill": ["refreshRate", "Adjust the frame rate to your movement to reduce power use during quieter moments."],
  "amd:chill_min": ["refreshRate", "Set the frame rate Radeon Chill targets when there is little movement."],
  "amd:chill_max": ["refreshRate", "Set the highest frame rate Radeon Chill targets during active play."],
  "amd:sharpening": ["video", "Enhance fine details in the image rendered by the game."],
  "amd:sharpening_value": ["video", "Set how strongly Radeon Image Sharpening emphasizes edges and details."],
  "amd:display_brightness": ["displayBrightness", "Adjust the brightness of the image through the Radeon driver."],
  "amd:display_contrast": ["displayBrightness", "Adjust the difference between light and dark areas of the image."],
  "amd:display_saturation": ["palette", "Adjust the intensity of colors on the display."],
  "amd:display_temperature": ["palette", "Choose a lower temperature for warmer colors or a higher temperature for cooler colors."],
  resolution: ["video", "Preview a resolution supported by the current display."],
  "refresh-rate": ["refreshRate", "Preview a refresh rate supported by the current resolution."],
  hdr: ["hdr", "Set HDR on a supported display."],
  "display-brightness": ["displayBrightness", "Adjust the brightness of the active display."],
  amd: ["settings", "Adjust the Radeon features supported by your graphics driver."],
  hero: ["layoutFull", "Choose how artwork fills the game and app background."],
  trailers: ["video", "Play trailers behind the selected game when available."],
  "details-trailer": ["film", "Display available trailers on game detail pages."],
  "news-country": ["news", "Choose the country for news sources and recommendations."],
  "news-topics": ["news", "Select the topics that appear in News."],
  "news-feeds": ["newsSources", "Choose which publishers appear in your News feed."],
  widgets: ["apps", "Choose which widgets appear in the Control Center."],
  notifications: ["notifications", "Set how and where each type of notification appears."],
  weather: ["weatherLocation", "Set the location used for weather forecasts and the temperature."],
  "weather-units": ["temperature", "Choose Celsius or Fahrenheit."],
  "mode-desktop": ["desktopMode", "Start from the Windows desktop when you sign in."],
  "mode-gaming": ["gamingMode", "Open Aster full screen when you sign in to Windows. If Aster stops responding after sign-in, hold Ctrl+Alt+Shift+D to open the desktop. If holding it has no effect, press the shortcut twice within two seconds."],
  "gaming-switch": ["gamingMode", "Change the current Windows startup experience."],
  "switch-to-desktop": ["desktopMode", "Switch to the Windows desktop."],
  "switch-to-gaming": ["gamingMode", "Switch to the full-screen Aster interface."],
  "gaming-splash": ["mark", "Preview and personalize the Gaming Mode startup animation."],
  "gaming-splash-enabled": ["startupScreen", "Choose whether to show the Gaming Mode startup screen."],
  "gaming-splash-logo": ["startupLogo", "Choose the logo displayed during Gaming Mode startup."],
  "gaming-splash-motion": ["startupMotion", "Show animated dots behind the startup logo."],
  "gaming-splash-intensity": ["startupIntensity", "Set how visible the dots are behind the startup logo."],
  "gaming-splash-color": ["startupColor", "Choose the color of the dots shown at startup."],
  "gaming-splash-preview": ["startupPreview", "Play the startup preview with the current settings."],
  minimize: ["gamepad", "Put Aster in the background while a launched title is running."],
  language: ["language", "Change the language used by the Aster interface."],
  "keyboard-layout": ["settings", "Choose how the keys of the on-screen keyboard are arranged. Automatic follows the language; accented letters always follow the language."],
  "startup-open": ["settings", "Aster opens by itself after you sign in to Windows, in the mode chosen below."],
  "read-notices-aloud": ["notifications", "A screen reader such as NVDA or Narrator reads the notices Aster shows over a game: achievements, friends, downloads."],
  setup: ["setupChecklist", "Open the guided setup to revisit your choices."],
  backup: ["download", "Save or restore portable preferences, artwork and Launch Curtains in a ZIP file."],
  diagnostics: ["diagnostics", "Save a local report with Aster and Windows versions, hardware, recent games and apps, window activity, downloads and errors. Aster won’t send it anywhere."],
  "support-development": ["credits", "One person develops and maintains Aster. Even a small donation helps keep the project going."],
  update: ["download", "Check for an Aster update or install the available version."],
  "aster-update": ["circle-arrow-up", "Check for a new version of Aster, read what changes and install it from here."],
  "network-wifi-switch": ["settings", "Turn this PC's Wi-Fi on or off."],
  "network-join": ["settings", "See the Wi-Fi networks nearby and join one."],
  "network-wifi:": ["settings", "Open this Wi-Fi network to connect, disconnect, change its settings or remove it."],
  "network-cable:": ["settings", "Open this cable connection to change its settings or turn it off."],
  "network-connect": ["settings", "Connect to this network now."],
  "network-disconnect": ["settings", "Disconnect from this network. Its password stays saved."],
  "network-turn-off": ["settings", "The network adapter of this cable stays off until you turn it on again. Windows asks for your permission."],
  "network-turn-on": ["settings", "Turn the network adapter of this cable back on. Windows asks for your permission."],
  "network-auto": ["settings", "Join this network by itself whenever it is in range."],
  "network-metered": ["settings", "Windows and many apps use less data on this network. Useful with a phone hotspot or a plan with a data limit."],
  "network-type": ["settings", "Private lets the other devices at home find this PC. Public hides it: choose it for networks you don't know. Windows asks for your permission."],
  "network-random": ["settings", "The network sees a made-up hardware address, so this PC is harder to follow from place to place. Some networks accept only the real one."],
  "network-password": ["settings", "If the password of this network has changed, enter the new one here."],
  "network-ip-mode": ["settings", "The router normally chooses the address. With Manual you enter it yourself, and it applies to every network this adapter uses."],
  "network-ip": ["settings", "The address of this PC on the network, such as 192.168.1.50."],
  "network-mask": ["settings", "In a home network it is usually 255.255.255.0."],
  "network-gateway": ["settings", "Usually the address of the router, such as 192.168.1.1."],
  "network-dns-mode": ["settings", "DNS servers turn website names into addresses. The router normally chooses them; with Manual you can use others, such as 1.1.1.1 or 8.8.8.8."],
  "network-dns1": ["settings", "The first server this PC asks."],
  "network-dns2": ["settings", "This PC asks it when the first one doesn't answer. You can leave it empty."],
  "network-save": ["settings", "Apply the address and DNS servers you entered. Windows asks for your permission."],
  "network-security": ["settings", "Information from Windows about this connection."],
  "network-fact-ip": ["settings", "Information from Windows about this connection."],
  "network-fact-mask": ["settings", "Information from Windows about this connection."],
  "network-fact-gateway": ["settings", "Information from Windows about this connection."],
  "network-fact-dns": ["settings", "Information from Windows about this connection."],
  "network-ipv6": ["settings", "Information from Windows about this connection."],
  "network-mac": ["settings", "Information from Windows about this connection."],
  "network-speed": ["settings", "Information from Windows about this connection."],
  "network-adapter": ["settings", "Information from Windows about this connection."],
  "network-remove": ["settings", "This PC forgets the network and its password, and no longer joins it by itself."],
  "windows-update": ["download", "See which Windows updates are waiting and install them from here."],
  credits: ["credits", "View the Aster version and project credits."],
  "system-sleep": ["settings", "The PC goes to sleep. When it wakes, Aster is where you left it."],
  "system-restart": ["settings", "Restart Windows after saving Aster’s settings."],
  "system-shutdown": ["settings", "Shut down Windows after saving Aster’s settings."],
  "system-quit": ["settings", "Close Aster and leave Windows running."],
  "category-appearance": ["settings", "Manage language, appearance, time, weather, trailers, the screensaver and news."],
  "category-video": ["video", "Adjust the active display and supported graphics driver controls."],
  "category-audio": ["audio", "Adjust interface sounds, background music and Windows audio devices."],
  "category-devices": ["settings", "Manage the connected controllers, add new ones and install their drivers."],
  "category-library": ["libraryRefresh", "Manage the games and folders included in your library."],
  "category-accounts": ["accounts", "Manage accounts for your stores and media services."],
  "category-gaming": ["gamingMode", "Choose how Windows and Aster start in Gaming Mode."],
  "category-center": ["apps", "Choose Control Center widgets, notifications and weather settings."],
  "category-emulation": ["emulator", "Configure emulators, ROM folders and achievements."],
  "emulation-graphics": ["graphicsCard", "Choose the default graphics quality and display options Aster applies when launching games with a compatible emulator."],
  "emu-native-settings": ["adjustments", "Change this emulator's native settings, including graphics and audio where available."],
  "category-artwork": ["photo", "Choose a cover format and badges, then fill in missing artwork."],
  "category-gameThemes": ["music", "Find and manage the tracks played on game pages."],
  "category-music": ["music", "Manage your music sources, library and playback."],
  "category-cinema": ["video", "Choose languages, subtitles, sound, picture and downloads for Stremio."],
  "category-system": ["settings", "Manage setup, backups, diagnostics and updates."],
  "show-seconds": ["clock", "Show seconds on the top bar clock."],
  "show-clock-weather": ["weatherLocation", "Show the current temperature beside the clock."],
  "add-game-folder": ["collection", "Link a folder so Aster can add the games it finds there."],
  "sync-game-folders": ["libraryRefresh", "Rescan all linked folders for added or removed games."],
  "game-folder-": ["collection", "Review and manage the linked folder {name}."],
  "retry-folders": ["libraryRefresh", "Try loading the list of linked game folders again."],
  "iidb-key": ["photo", "Save your iiDB key to look up game artwork in iiSU."],
  "emulator-new": ["emulator", "Select a platform and configure an emulator and its ROM folder."],
  "emulation-library-setup": ["collection", "Set up your emulation library from your ROM folders."],
  "emulation-add-platform": ["emulator", "Select a platform and configure an emulator and its ROM folder."],
  "emulation-folders": ["collection", "Manage the folders Aster checks for emulated games."],
  "emulation-enhancements": ["photo", "Make your emulated games look better: a 16:9 picture and HD textures."],
  "emulation-audio": ["volume", "Applies to compatible emulators."],
  "emulation-widescreen": ["layoutWide", "Emulated games fill a modern TV. Games drawn for older screens use their Widescreen Patch where one exists. Each game can choose otherwise in its own menu."],
  "emulation-textures-download": ["download","Aster checks its catalogue for Texture Packs that match your games."],
  "emulation-enhancements-widescreen": ["layoutWide", "Emulated games fill a modern TV. Games drawn for older screens use their Widescreen Patch where one exists. Each game can choose otherwise in its own menu."],
  "emulation-enhancements-textures": ["download", "Aster checks its catalogue for Texture Packs that match your games."],
  "emulation-enhancements-game": ["photo", "Sharper textures redrawn by fans for this game."],
  "emulation-textures-manage": ["photo", "Every Texture Pack installed for your games: remove one, or find new ones."],
  "emulation-folder-add": ["collection", "Add a folder to review in emulation setup."],
  "emulation-folder-remove": ["trash", "Aster stops scanning this folder. Your files stay on your PC."],
  "emulation-custom-emulator": ["emulator", "Choose an emulator executable and set its options yourself."],
  "emulation-library-refresh": ["libraryRefresh", "Find new games in your configured emulation folders in the background."],
  "emulation-library-remove": ["trash", "Aster removes the games from its library and deletes the artwork, themes and soundbites saved only for those games. ROMs, saves and emulator settings stay on your PC. Texture Packs are not deleted: you can remove them from Manage Texture Packs."],
  "emulator-detect": ["emulator", "Scan for installed emulators and ROM folders."],
  "emulator-root": ["collection", "Choose the main folder that contains your emulators or ROM collections."],
  "emulator-profile-": ["emulator", "Edit the emulator, ROM folder and launch options for {name}."],
  "music-folder-": ["folderMusic", "Select {name} for playback or remove it from the music library."],
  "artist-auto": ["photo", "Look up missing artist pictures when updating the music library."],
  "artist-search": ["photoSearch", "Search for missing artist pictures in the local music library."],
  "music-volume": ["systemVolume", "Adjust the volume of local music."],
  "speaker-levels": ["audioOutput", "Adjust individual speaker levels for the current audio output."],
  "music-equalizer": ["audioWave", "Adjust the sound of Spotify and local music."],
  "music-shuffle": ["music", "Play upcoming tracks in a random order."],
  "music-repeat": ["music", "Choose whether to repeat the queue, the current track or neither."],
  "torrent-profile": ["download", "How much of your connection torrent downloads may use. Maximum finishes sooner but can slow down other devices at home."],
  "cinema-download-sort": ["download", "The order of your downloads: by download date, by title or by release year."],
  "display-monitor": ["video", "Choose the display whose picture settings you want to adjust."],
  "nvidia:fxaa": ["video", "Smooth jagged edges using NVIDIA FXAA."],
  "nvidia:vsync": ["refreshRate", "Synchronize rendered frames with your display to reduce tearing."],
  "nvidia:power": ["video", "Choose how the NVIDIA graphics driver balances performance and power."],
  "nvidia:triple": ["video", "Use a third frame buffer for supported OpenGL games."],
  "gaming-auto-sign-in": ["accounts", "Skip the Windows sign-in screen at startup and when waking from sleep for this account, like a living-room console. Windows asks for this account’s password once and stores it encrypted in Windows LSA Secrets. Applies to this PC; turning it off restores the previous settings and removes the stored secret."],
  "gaming-lock-on-exit": ["settings", "Require your Windows password, PIN or Windows Hello whenever you leave Gaming Mode for the desktop, including recovery shortcuts. Temporary desktops opened for Store games stay unlocked."],
  "gaming-stream-services": ["video", "Start installed streaming services when Gaming Mode starts."],
  "xbox-game-bar": ["gamepad", "Let the controller Home button open Xbox Game Bar while playing Xbox games."],
  "gaming-hide-pointer": ["settings", "Hide the mouse pointer when it is idle in Gaming Mode."],
  "gaming-pointer-delay": ["clock", "Set how long the pointer stays visible after mouse movement."],
  "gaming-startup-apps": ["apps", "Choose which Windows programs open with Gaming Mode."],
  "backup-create": ["download", "Save your Aster settings and custom artwork to a backup file."],
  "backup-restore": ["download", "Open an Aster backup to restore settings and custom artwork."],
  "acc-epic": ["accounts", "Sign in to sync your Epic Games library. Aster then downloads, installs and starts your Epic games itself, without the Epic Games Launcher."],
  "acc-amazon": ["accounts", "Sign in to sync your Amazon Games library. Aster then downloads, installs and starts your Amazon games itself, without the Amazon Games app."],
  "acc-spotify-library": ["music", "Authorize access to your Spotify library, playlists and followed artists."],
  "acc-spotify-playback": ["music", "Authorize the Spotify playback connection separately from library access."],
  "spotify-account": ["music", "Manage your Spotify sign-in and playback connection."],
  "youtubeMusic-account": ["music", "Manage the Google account used for YouTube Music."],
  "spotify-cache": ["music", "Keep Spotify catalog results locally to make repeated browsing faster."],
  "youtubeMusic-cache": ["music", "Keep YouTube Music catalog results locally to make repeated browsing faster."],
  "spotify-clear-cache": ["trash", "Remove cached Spotify catalog results from this PC."],
  "youtubeMusic-clear-cache": ["trash", "Remove cached YouTube Music catalog results from this PC."],
  "notice-theme": ["palette", "Choose the appearance of notification banners."],
  "notice-position": ["layoutFull", "Choose where notification banners appear on the screen."],
  "notice-size": ["layoutWide", "Make notification banners smaller, in Aster and over your games."],
  "notice-global-volume": ["systemVolume", "Set the default sound level used by notifications."],
  "notice-delivery": ["notifications", "Choose whether {name} appears as a banner or only in history."],
  "notice-duration": ["clock", "Set how long a {name} banner stays on screen."],
  "notice-volume": ["systemVolume", "Set the sound level for {name} or use the global level."],
  "notice-preview": ["notifications", "Play a test notification for {name} using the current settings."],
  "notice-steamFriends-online": ["notifications", "Get a notification when a Steam friend comes online. Many friends at once, as when Steam reconnects, raise none. While you play, Steam notifications wait."],
  "notice-steamFriends-messages": ["notifications", "Get a notification for each new Steam chat message, with the friend’s name and the text. Invitations and spoilers show only who wrote. Messages stay unread in Steam."],
  "notice-steamFriends-games": ["notifications", "Get a notification when a Steam friend invites you to join the game they are playing."],
  "notice-steamFriends-chats": ["notifications", "Get a notification when a Steam friend invites you to a group chat or a voice channel, or calls you."],
  "widget-":["apps", "Show the {name} widget in the Control Center."],
  "startup-app": ["apps", "Choose whether {name} opens when Gaming Mode starts."],
  "hidden-game": ["hidden", "Make {name} visible in the library again."],
  "music-folder-select": ["folderMusic", "Use this folder for local music playback."],
  "music-folder-remove": ["trash", "Remove this folder from the music library without deleting its files."],
  "music-folder-keep": ["folderMusic", "Leave this folder in the music library."],
  "linked-folder-sync-folder": ["libraryRefresh", "Scan this folder now for added or removed games."],
  "linked-folder-exclusions": ["hidden", "Review which files and subfolders are skipped when scanning."],
  "linked-folder-unlink-folder": ["collection", "Stop syncing this folder without deleting its files."],
  "linked-folder-exclude-folder": ["hidden", "Skip the selected subfolder when scanning the linked folder."],
  "linked-folder-exclude-file": ["hidden", "Skip the selected file when scanning the linked folder."],
  "linked-folder-include": ["collection", "Include {name} in future scans again."],
  "stremio-sections": ["apps", "Choose which rows appear in Stremio’s Home and in what order: turn off the ones you don’t want and move the others up or down."],
  "stremio-backdrop-trailers": ["video", "On Stremio’s Home, show the trailer for the selected film or series in the background when available."],
  "stremio-trailer-audio": ["systemVolume", "Play the sound of trailers on Stremio’s Home. Turn this off to watch them silently."],
  "reset-guides": ["help", "Aster explains each screen the first time you open it. Select this to see those short guides again, from the start, on every screen."],
  "stremio-audio-language": ["audioOutput", "The audio track to pick when a video has more than one. Original audio keeps the film’s main track; with a language, Aster picks it whenever it’s available."],
  "stremio-subtitle-language": ["subtitles", "The subtitle language Aster looks for first. Its tracks appear at the top of the subtitle list during playback."],
  "stremio-auto-subtitles": ["subtitles", "Whether subtitles in your language turn on by themselves. “Only when the audio is in another language” turns them on when the video has no audio in your audio language, and leaves them off when it does."],
  "stremio-caption-size": ["typography", "How big subtitles are on screen. Normal suits most TVs seen from the sofa."],
  "stremio-caption-font": ["typography", "The typeface of subtitles. Modern is the easiest to read."],
  "stremio-caption-color": ["palette", "The color of subtitle text. Yellow stands out better on bright scenes."],
  "stremio-caption-edge": ["typography", "A shadow or outline around the letters keeps subtitles readable even without a background."],
  "stremio-caption-background": ["palette", "How dark the box behind subtitles is. Lower it to see more of the picture, raise it on busy scenes."],
  "stremio-caption-delay": ["clock", "Moves subtitles when they don’t match the voices. Positive values show them later, negative values earlier."],
  "stremio-speakers": ["audioOutput", "How many speakers your system has. Automatic follows Windows; change it only if sound comes from the wrong speakers."],
  "stremio-passthrough": ["audioOutput", "With an AV receiver connected over HDMI or optical cable, sends Dolby and DTS audio as it is, so the receiver decodes it. Leave it off with a TV, headphones or ordinary speakers."],
  "stremio-exclusive": ["audioOutput", "The player takes the audio device for itself, bypassing the Windows mixer. Some receivers need it for TrueHD and DTS-HD; other apps stay silent meanwhile."],
  "stremio-night": ["systemVolume", "Softens explosions and lifts quiet passages, to watch late at night without disturbing anyone."],
  "stremio-dialogue": ["systemVolume", "Raises voices over music and effects. Useful when dialogue is hard to hear on a TV or stereo speakers."],
  "stremio-boost": ["systemVolume", "Lets the volume go up to 150% for videos recorded too quietly. At high levels the sound may distort."],
  "stremio-audio-delay": ["clock", "Moves the audio when it doesn’t match the lips. Positive values play it later, negative values earlier."],
  "stremio-engine": ["video", "The native player opens every format, HDR and surround sound. Choose the web player only if the native one doesn’t start."],
  "stremio-hwdec": ["video", "The graphics card decodes the video and leaves the processor free. Choose Compatible if the picture stutters or shows colored blocks; Off only as a last resort."],
  "stremio-hdr": ["hdr", "On an HDR display, HDR movies stay in HDR. Choose Always convert to SDR if colors look washed out or too dark."],
  "stremio-quality": ["video", "High sharpens the picture when it’s enlarged, but needs a powerful graphics card. Go back to Balanced if the video stutters."],
  "stremio-smooth": ["video", "Removes small jerks in camera pans when the video’s frame rate doesn’t match the display. It doesn’t add made-up frames."],
  "stremio-deinterlace": ["video", "Removes the comb-like lines of old TV recordings. Automatic does it only when the video needs it."],
  "stremio-cache": ["download", "How much of the video to load ahead while you watch. More avoids pauses on slow connections but uses more memory. The default is 2 minutes."],
  "news-pref-country": ["weatherLocation", "Use {name} as the region for suggested news sources."],
  "news-pref-topics": ["news", "Include articles about {name} in your news feed."],
  "news-pref-sources": ["newsSources", "Choose whether articles from {name} appear in your news feed."],
  "news-pref-add": ["newsSources", "Add a publisher by entering its RSS or Atom feed address."],
  "tabs-overview": ["apps", "Choose whether {name} appears in the navigation menu and change its icon."],
  "tabs-fixed": ["apps", "Change the icon for {name}, which always appears in the navigation menu."],
  "tabs-rename": ["typography", "Change this section’s name in the navigation menu."],
  "tabs-match": ["collection", "Choose whether games must match all rules or at least one."],
  "tabs-add-rule": ["collection", "Add a condition that decides which games appear here."],
  "tabs-remove": ["trash", "Remove this section and keep its games in the library."],
  "tabs-rule": ["collection", "Edit the {name} condition that filters games in this section."],
  "tabs-rule-add": ["collection", "Use {name} as a condition for games in this section."],
  "tabs-rule-remove": ["trash", "Remove this condition from the section."],
  "tabs-rule-exclude": ["collection", "Choose whether matching games are included or excluded."],
  "emu-preset": ["emulator", "Use {name} as the starting point for a new emulator profile."],
  "emu-guided": ["emulator", "Configure the detected consoles and review the games found for each one."],
  "emu-guided-select": ["emulator", "Choose whether to include this console in the setup and ROM import."],
  "emu-guided-retry": ["emulator", "Review the result and retry setup if this console needs attention."],
  "emu-guided-fullscreen": ["emulatorGamepad", "Launch games in full screen when the selected emulator supports it."],
  "emu-detected": ["emulator", "Use the detected emulator or ROM location for {name}."],
  "emu-executable": ["emulator", "Choose which executable starts the emulator."],
  "emu-extensions": ["collection", "Set which file extensions Aster recognizes as games for this emulator."],
  "emu-name": ["typography", "Set the name used to identify this emulator profile in Aster."],
  "emu-argument": ["settings", "Add or edit a command-line argument passed to the emulator at launch."],
  "emu-update": ["download", "Check the official emulator release or install an available update."],
  "emu-install": ["download", "Obtain the official emulator distribution."],
  "emu-core": ["emulator", "Choose the RetroArch core that opens games for this profile."],
  "emu-advanced": ["settings", "Show additional settings for file formats and launch arguments."],
  "emu-bios": ["collection", "Configure or verify the firmware files this emulator needs."],
  "emu-official": ["emulator", "Open the emulator or its official configuration instructions."],
  "emu-rom-folder": ["collection", "Choose the folder that contains ROM files for this profile."],
  "emu-save": ["emulator", "Keep these settings in an emulator profile."],
  "emu-save-import": ["collection", "Save the profile and review the ROMs inside the selected folder."],
  "emu-import": ["collection", "Review the ROMs to add to the library with this profile."],
  "emu-remove": ["trash", "Remove this emulator profile from Aster without deleting its files."],
  "emu-keep": ["emulator", "Keep this emulator profile and return to its settings."],
  "emu-confirm": ["collection", "Add the checked ROMs to your game library."],
  "emu-filter": ["photoSearch", "Narrow the ROM list by game or file name."],
  "emu-all": ["collection", "Change the selection for all ROMs in the current results."],
  "emu-page": ["collection", "Move between pages of ROM results."],
  "emu-rom": ["gamepad", "Choose whether {name} is added to the game library."],
  "emu-next": ["emulator", "Continue to the next step with the current choices."],
  "device-": ["gamepad", "{name} is connected to the PC. If it is paired over Bluetooth, select it to unpair it."],
  "devices-none": ["gamepad", "Aster lists every controller the PC sees: Bluetooth, 2.4 GHz receivers and cables, wheels, guitars and flight sticks included. Select this to pair a new one."],
  "pad-haptics": ["gamepad", "Feel each move and each button on the DualSense: a tap on the side you move to, lighter going up, a little firmer going down, firmer still when you change tab, and on both sides when you select, go back or reach the end of a list. Only for DualSense controllers."],
  "home-combo": ["gamepad", "For a controller whose Home button another program takes, or that has none: Home opens with the buttons you choose. The controller’s mouse and keyboard then turn on or off with that combination + R1 instead of Home + Start, and the volume changes with that combination + LT or RT."],
  "home-shortcut": ["gamepad", "Press these buttons together to open the Control Center, or hold them to open Window Management. While holding them, press R1 to turn the controller’s mouse and keyboard on or off for whatever is in front, games included, or LT and RT to change the volume."],
  "display-output": ["video", "Choose the screen where Aster and the games you start appear."],
  "setup-pad": ["gamepad", "When a launcher or installer asks for administrator access, Aster offers to use the controller as a mouse. Select «Enable controls» to request permission again."],
  "devices-connect": ["gamepad", "Search for Bluetooth controllers, keyboards and other devices nearby, and pair them with the PC."],
  "pad-shortcuts": ["gamepad", "See again what the controller does everywhere, in games too: the Control Center, the window dashboard, the volume, the mouse and keyboard."],
};

function SettingsHelpIcon({ id, icon }: { id: string; icon: string }) {
  const service = id.startsWith("amd:") ? "amd" : id.replace(/^(src-|acc-)/, "");
  if (hasSettingsServiceIcon(service)) return <SettingsServiceIcon service={service} />;
  if (icon === "desktopMode" || icon === "gamingMode") return <ModeIcon mode={icon === "desktopMode" ? "desktop" : "gaming"} />;
  if (hasSettingsShortcut(id)) return <SettingsShortcutIcon id={id} fallback={<AsterIcon name={icon} />} />;
  if (icon === "weatherLocation") return <WeatherLocationIcon strokeWidth={5} />;
  return <AsterIcon name={icon} />;
}

type ContextItem = { id: string; label: string; destination?: "desktop" | "gaming"; description?: string; detail?: string; icon?: string };

/** The explanation shown beside a setting, in the current language: what Settings search also looks into. */
export function settingHelpText(id: string, localized = true) {
  const entry = help[id];
  return entry ? localized ? t(entry[1]) : entry[1] : "";
}

export function SettingsContext({ item, square, showCounts, categories, preview, choice, after, illustration }: {
  item: ContextItem;
  square?: boolean;
  showCounts?: boolean;
  categories?: RefObject<HTMLDivElement | null>;
  preview?: ReactNode;
  illustration?: ReactNode;
  choice?: ReactNode;
  /** Shown under the explanation, such as the subtitle preview. */
  after?: ReactNode;
}) {
  const aside = useRef<HTMLElement>(null);
  const block = useRef<HTMLDivElement>(null);
  const theme = item.id.startsWith("theme:") ? item.id.slice(6) : null;
  const swatch = item.id.startsWith("accent:") ? item.id.slice(7) : null;
  const helpId = item.id === "gaming-switch" && item.destination ? `switch-to-${item.destination}` : item.id;
  const notification = NOTIFICATION_CATEGORIES.find(category => helpId.startsWith(`notice-${category}-`));
  const family = ["game-folder-", "music-folder-", "emulator-profile-", "widget-", "device-", "emu-auto-", "network-wifi:", "network-cable:"]
    .find(prefix => helpId.startsWith(prefix) && helpId !== "emu-auto-detect");
  const context = help[helpId] ?? (notification ? help["notice-" + helpId.slice(notification.length + 8)] : family ? help[family] : undefined);
  const emulationSquare = square;
  const icon = item.icon ?? (item.id === "cover-shape" && square || item.id === "emulation-cover-shape" && emulationSquare ? "square" : context?.[0] ?? (item.id.startsWith("acc-") ? "accounts" : "settings"));
  const description = theme ? t(theme === "light" ? "Use light surfaces throughout the interface." : "Use dark surfaces throughout the interface.")
    : swatch !== null ? t(swatch ? "Use this color for highlights and selected controls." : "Uses a color from the artwork currently shown.")
    : item.description ?? (context ? t(context[1], { name: notification ? t(NOTIFICATION_LABELS[notification]) : item.label }) : item.id.startsWith("src-")
    ? t("Include installed games from {store} in the library scan.", { store: item.label })
    : item.id.startsWith("acc-") ? t("View or connect your {service} account in Aster.", { service: item.label }) : item.detail);
  useLayoutEffect(() => {
    const list = categories?.current;
    const panel = aside.current;
    const content = block.current;
    const first = list?.firstElementChild;
    const last = list?.lastElementChild;
    if (!list || !panel || !content || !first || !last) return;
    const align = () => {
      const pane = panel.getBoundingClientRect();
      const visibleList = list.getBoundingClientRect();
      const top = Math.max(first.getBoundingClientRect().top, visibleList.top);
      const bottom = Math.min(last.getBoundingClientRect().bottom, visibleList.bottom);
      const height = content.getBoundingClientRect().height;
      const preferred = (top + bottom - height) / 2 - pane.top;
      const offset = Math.max(0, Math.min(preferred, pane.height - height));
      content.style.setProperty("--settings-context-offset", `${offset}px`);
    };
    align();
    const resize = new ResizeObserver(align);
    for (const element of [list, panel, content, ...list.children]) resize.observe(element);
    list.addEventListener("scroll", align, { passive: true });
    return () => {
      resize.disconnect();
      list.removeEventListener("scroll", align);
    };
  }, [categories, !!description]);
  if (!description) return null;
  return <aside className="aster-settings-context" ref={aside} aria-label={item.label} data-settings-help={item.id}>
    <div className="aster-settings-context-block" ref={block}>
      <span className="aster-setting-context-icon" aria-hidden="true">{illustration ?? <SettingsHelpIcon id={item.id} icon={icon} />}</span>
      {preview}
      {item.id === "game-counts" && <div className="aster-setting-count-demo" aria-hidden="true">
        {t("Library")}{showCounts && <span>46</span>}
      </div>}
      <p>{description}</p>
      {choice != null && <p className="aster-settings-context-choice">{choice}</p>}
      {after}
      {theme ? <div className="aster-setting-theme-demo" data-theme={theme} aria-hidden="true">
        <i /><i /><i />
      </div> : swatch !== null ? <span className={`aster-setting-accent-demo${swatch ? "" : " is-automatic"}`}
        style={swatch ? { "--settings-swatch": swatch } as CSSProperties : undefined} aria-hidden="true" /> : null}
    </div>
  </aside>;
}
