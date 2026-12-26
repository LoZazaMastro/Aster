import { useSurfaceSuspended } from "../surface";
import { byEmulatorLabel, emulatorProfileLabel } from "../emulatorLabel";
import { useWidgetAvailability } from "../widgetAvailability";
import { previewPadLight } from "../padLight";
import { PanelRowAction } from "../components/PanelList";
import { AccountCard, type AccountAction } from "../components/AccountCard";
import { ShellPowerConfirmation, SYSTEM_POWER_ACTIONS, type SystemPowerAction } from "../components/ShellPowerConfirmation";
import { defaultSpotifyQuality, spotifyConnectQuality, spotifyConnectStatus, spotifyProfileStatus, type SpotifyQuality } from "../spotifyConnect";
import { SpotifyProfileAccount } from "../components/SpotifyProfileAccount";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence } from "motion/react";
import { api, isTauri } from "../api";
import { achievementLinks } from "../achievementLinks";
import { useScreenEntry } from "../motion";
import { useEaConnection } from "../useEaConnection";
import { transitionSettings } from "../settingsTransition";
import { requestShellPowerAction } from "../shellPower";
import { canQuitAster, useRuntimeMode, useWindowsStartupMode } from "../runtimeMode";
import { DEFAULT_ACCENT, DEFAULT_WIDGETS, patchAster, persistInterfaceMusic, saveStartupChoice, setAsterTheme, type StartupChoice, visibleWidgets, widgetSettingsVersion } from "../aster";
import { invoke, syncLinkedGameFolders, externalStoreStatus, stremioStatus, type ExternalStore } from "../asterApi";
import { cinemaDownloadsAvailable, cinemaSeekIntervals, cinemaShoulderSeekIntervals, relocateCinemaDownloads } from "../cinemaState";
import { DATE_FORMATS, TIME_FORMATS, dateText } from "../clock";
import { exportAsterDiagnostics } from "../diagnostics";
import { DiscordAccount } from "../components/DiscordAccount";
import { DisplayModeConfirmation, useDisplayControls } from "../components/DisplayModePanel";
import { AccountFlow, steamCopy, xboxCopy } from "../components/AccountFlow";
import { AchievementSettings } from "../components/AchievementSettings";
import { ActionConfirmation } from "../components/ActionConfirmation";
import { AddGame } from "../components/AddGame";
import { useNvidiaControls } from "../components/nvidiaControls";
import { useRadeonControls, type RadeonScale } from "../components/amdControls";
import { AsterBackupPanel } from "../components/AsterBackupPanel";
import { AccentSwatches, appearanceAccents, appearanceThemes, accentChoice, ThemeCards, themeChoice } from "../components/AppearanceChoices";
import { AmazonGamesIcon } from "../components/AmazonGamesIcon";
import { AsterCredits } from "../components/AsterCredits";
import { ModeIcon } from "../components/AsterIcon";
import { ArtworkSourcesSettings } from "../components/ArtworkSourcesSettings";
import { IidbLogo } from "../components/IidbLogo";
import { CoverBatch, coverBatchTitle, startCoverBatch } from "../components/CoverBatch";
import { EXTERNAL_STORES, ExternalStoreLink, usesInstalledStoreLibrary, type ExternalStoreState } from "../components/ExternalStoreLink";
import { AsterIcon, PanelList, PreferenceDropdown, SetupScroll, VolumeSlider, useHints, type PreferenceOption } from "../ui";
import { FolderPicker } from "../components/FolderPicker";
import { EmulationFoldersSettings } from "../components/EmulationFoldersSettings";
import { EmulationTexturesDownload } from "../components/EmulationTexturesDownload";
import { previewScreensaver } from "../screensaverPreview";
import { EMULATION_AUDIO_LABELS, EMULATION_AUDIO_LAYOUTS } from "../components/EmulationAudio";
import { EmulationTextureManager } from "../components/EmulationTextureManager";
import { LinkedGameFolders, useLinkedFolders } from "../components/LinkedGameFolders";
import { SettingsGameFolderImport } from "../components/GameFolderImport";
import { GamingStartupProcesses } from "../components/GamingStartupProcesses";
import { InstalledGamesDialog } from "../components/InstalledGamesDialog";
import { WindowsUpdate } from "../components/WindowsUpdate";
import { useControllerDriverRows } from "../components/ControllerDriverRows";
import { AsterUpdates } from "../components/AsterUpdates";
import { useAsterUpdate } from "../asterUpdate";
import { BluetoothMark, BluetoothPairing, connectionLabel, ControllerMark, controllerAction, controllerHelp, UnpairConfirmation, useConnectedControllers } from "../components/DevicesPanel";
import type { ConnectedController, Network } from "../api";
import { DEVICE_ICONS } from "../components/deviceIcons";
import { ShortcutGlyph } from "../components/ShortcutGlyph";
import { GameThemeBatch, gameThemeBatchTitle } from "../components/GameThemeBatch";
import { GameThemeDownloadConfirmation } from "../components/GameThemeDownloadConfirmation";
import { GameSoundbiteDeleteConfirmation } from "../components/GameSoundbiteDeleteConfirmation";
import { StreamingThemesClearConfirmation } from "../components/StreamingThemesClearConfirmation";
import { SourceIcon, HomeShortcutGlyph, PadControlShortcutGlyph } from "../components/Glyph";
import { HOME_BUTTONS, homeShortcutIndex } from "../homeShortcut";
import { PadShortcutsSheet } from "../components/PadShortcuts";
import { emulationConsoleName } from "../components/EmulationConsoleMark";
import { HomeMediaIcon } from "../components/HomeMediaIcon";
import { InterfaceMusicTrackPicker } from "../components/InterfaceMusicSettings";
import { MusicAccount } from "../components/MusicAccount";
import { useNotificationSettingsRows } from "../components/NotificationSettings";
import { NewsPreferences, newsCountryChoice } from "../components/NewsPreferences";
import { SpeakerLevelsPanel } from "../components/SpeakerLevelsPanel";
import { MusicEqualizerPanel } from "../components/MusicEqualizerPanel";
import { clearProviderCatalogCache, providerCatalogCacheBytes, providerCatalogCacheEnabled, setProviderCatalogCacheEnabled } from "../providerCatalogCache";
import { MusicLibraryRefresh, startMusicLibraryRefresh } from "../components/MusicLibraryRefresh";
import { MusicFolderImport } from "../components/MusicImport";
import { StremioCaptionPreview } from "../components/StremioCaptionPreview";
import { captionBackgrounds, captionColorLabel, captionColors, captionDelayStep, captionEdgeLabel, captionEdges, captionFonts, captionSizes, captionAutoMode, cinemaCaptions, clampCaptionDelay, languagePreferenceOptions, maxCaptionDelay, playbackLanguageName, type CaptionAutoMode } from "../cinemaPlayback";
import { audioDelayStep, saveCinemaEngine, useCinemaEngine, type CinemaEngineSettings } from "../cinemaEngine";
import { CoreUpdateConfirmation, EmulatorProfiles, emulatorMaintenanceLabels } from "../components/EmulatorProfiles";
import { EmulationLibrarySetup } from "../components/SetupEmulation";
import { EmulationGraphicsSettings } from "../components/EmulationGraphicsSettings";
import { EmulatorNativeSettings } from "../components/EmulatorNativeSettings";
import { DEFAULT_EMULATION_GRAPHICS, EMULATION_GRAPHICS_PRESETS } from "../components/EmulationGraphicsControls";
import { hasSettingsShortcut, SettingsShortcutIcon } from "../components/SettingsShortcutIcon";
import { NetworkSettings, networkRowId, networkState, useNetworks, WifiJoin } from "../components/NetworkSettings";
import { SettingsContext, settingHelpText } from "../components/SettingsContext";
import { TextPrompt } from "../components/TextPrompt";
import { SetupWeather } from "../components/SetupWeather";
import { SpeakerTestPanel } from "../components/SpeakerTestPanel";
import { StremioLink } from "../components/StremioLink";
import { TabManager } from "../components/TabManager";
import { CinemaSectionManager } from "../components/CinemaSectionManager";
import { musicFolders } from "../homeMedia";
import { musicProviders } from "../musicProviders";
import { useServiceLinks } from "../serviceLinks";
import { useScrollFocus } from "../hooks";
import { usePowerControls } from "../usePowerControls";
import { useDeviceControls } from "../useDeviceControls";
import { gameThemeEffects, mediaVolume } from "../gameMedia";
import { errorText, LANGUAGES, locale, resolveLanguageId, t } from "../i18n";
import { KEYBOARD_LAYOUTS } from "../controllerKeyboardLayout";
import { activityEmulator, checkEmulatorUpdate, openEmulatorFolder, openEmulatorSetup, updateEmulator, type EmulatorMaintenance } from "../emulator";
import { EmulatorMark, emulatorMarkSource } from "../components/EmulatorMark";
import { notify } from "../notifications";
import { Layer, useInput, useInputDevice, usePadFamily, usePadProfile } from "../input";
import { sliderJump } from "../rightStick";
import { padButtonLabel } from "../padProfiles";
import { FirstVisitGuide, useFirstVisit, type GuideStep } from "../components/FirstVisitGuide";
import { cinemaText } from "../locales/cinema";
import { batchRoutes, useBatchQueue, type BatchId } from "../backgroundBatches";
import { returnFromSettings, useSettingsRoute } from "../settingsRoute";
import { activityOrigin, type ActivityOrigin } from "../activityFlights";
import { DEFAULT_SOUND_VOLUME, prepareControlFeedback, sliderSound, sound } from "../sound";
import { soundtrackVolume, type InterfaceMusicSettings } from "../interfaceMusic";
import { checkForUpdateNow, checkGamePass, chooseGamePass, configuredEmulationPlatforms, installUpdate, openSetup, refreshEmulatedLibrary, refreshInstalledLibrary, removeEmulatedLibrary, rescan, saveSettings, setHidden, toast, updatesHere, useStore } from "../store";
import type { EmulationAudioLayout, Settings as StoredSettings, Source } from "../types";
import { useYouTubeTool } from "../youtubeTool";
import "../components/raised-key.css";
import "./aster-settings.css";

type SettingIcon = Source | "gamepass" | "amazon" | "stremio" | "spotify" | "youtubeMusic" | "discord";
type SettingChoices = { onOpen?: () => void; selected: string; options: PreferenceOption[]; choose: (value: string) => void };
type ActionRow =
  | { kind: "toggle"; id: string; label: string; detail?: string; description?: string; value: boolean; icon?: SettingIcon; leading?: React.ReactNode;
    /** The leading mark is the whole title (a console's horizontal logo); the label is only read aloud. */
    markOnly?: boolean; set: (value: boolean) => void }
  | { kind: "slider"; id: string; label: string; value: number; set: (value: number) => void; adjust?: (direction: -1 | 1) => void; scale?: RadeonScale }
  | { kind: "button"; id: string; label: string; detail?: string; description?: string; value?: React.ReactNode; icon?: SettingIcon; leading?: React.ReactNode; mode?: "desktop" | "gaming"; destination?: "desktop" | "gaming"; choices?: SettingChoices; run: () => void };
type Row = ActionRow | { kind: "group"; label: string };

/** A row's own mark, when it is not the Tabler icon of its id (SettingsShortcutIcon). The explanation beside the
 *  list shows the same one: a row never has two different icons. */
function rowMark(item: ActionRow): React.ReactNode {
  if (item.kind === "slider") return undefined;
  if (item.leading) return item.leading;
  if (item.id === "iidb-key") return <IidbLogo />;
  if (item.icon === "amazon") return <AmazonGamesIcon />;
  if (item.icon === "stremio" || item.icon === "spotify" || item.icon === "youtubeMusic" || item.icon === "discord" || item.icon === "gamepass") return <HomeMediaIcon kind={item.icon} />;
  return item.icon ? <SourceIcon source={item.icon} /> : undefined;
}
const SCREENSAVER_MINUTES = [1, 3, 5, 10, 20, 30, 40, 50, 60];
const systemActions = Object.entries(SYSTEM_POWER_ACTIONS) as [SystemPowerAction, typeof SYSTEM_POWER_ACTIONS[SystemPowerAction]][];

type Flow = "windowsUpdate" | "asterUpdate" | "gamingStartupProcesses" | "steam" | "xbox" | ExternalStore | "stremio" | "add" | "tabs" | "cinemaSections" | "emulationGraphics" | "emulationLibrarySetup" | "emulationAddPlatform" | "emulationOffer" | "emulationLibraryRemove" | "emulationFolders" | "emulationFolderSearch" | "emulationTexturesDownload" | "emulationTextures" | "disableAudioControl"
  | "addGameFolder" | "linkedFolders" | "hiddenGames" | "installedGames" | "gameThemesStream" | "gameThemesDownload" | "gameSoundbitesDownload" | "texturesDownload" | "gameThemesDelete" | "gameSoundbitesDelete" | "ytdlpUpdate" | "gameThemesUnlink" | "coverVertical" | "coverSquare" | "missingLogos" | "missingBackgrounds" | "curtainBackgrounds" | "musicFolder" | "musicImport" | "manageMusicFolder" | "manageEmulator" | "removeMusic" | "credits" | "startupMode" | "autoSignIn" | "interfaceTrack" | "cinemaFolder"
  | "weather" | "artworkSources" | "iidbKey" | "newsCountry" | "newsTopics" | "newsFeeds" | "refreshMusic" | "spotify" | "spotifyLibrary" | "spotifyPlayback" | "youtubeMusic" | "emulators" | "retroAchievements" | "rpcs3Trophies" | "discord" | "backup" | "diagnostics" | "speakers" | "speakerLevels" | "musicEqualizer" | "artistSearch" | "bluetooth" | "wifiJoin" | "network" | "padShortcuts" | typeof SYSTEM_POWER_ACTIONS[SystemPowerAction]["id"] | null;
/** Pop-ups that fade in and out by themselves over Settings, without the page transition (139). */
// Pop-ups in the top layer (<dialog> opened with showModal) fade on their own. The page transition snapshots the screen
// without them while they are still transparent, then covers them: the pop-up appeared, vanished and came back.
// Andrea, 10 Dec: «Manage tabs» and the emulators' pop-ups too: the page fade under them read as a flash when opening and closing.
const POPUP_FLOWS: ReadonlySet<Flow> = new Set<Flow>(["bluetooth", "wifiJoin", "padShortcuts", "texturesDownload", "emulationTextures", "installedGames", "emulationLibraryRemove", "tabs", "cinemaSections", "manageEmulator", "disableAudioControl"]);

const CATEGORIES = [
  ["appearance", "General", "appearance"],
  ["video", "Video", "video"],
  ["audio", "Audio", "audio"],
  ["devices", "Devices", "system"],
  ["library", "Library", "library"],
  ["accounts", "Accounts", "accounts"],
  ["gaming", "Gaming Mode", "gaming"],
  ["center", "Control Center", "center"],
  ["emulation", "Emulation", "gamepad"],
  ["artwork", "Artwork", "photo"],
  ["gameThemes", "Game themes", "music"],
  ["music", "Music", "music"],
  ["cinema", "Stremio", "stremio"],
  ["system", "System", "system"],
] as const;
type Category = typeof CATEGORIES[number][0];
// Accounts is a page under Library. Keep its route for sign-in prompts and global search.
const SHOWN_CATEGORIES = CATEGORIES.filter(([id]) => id !== "accounts");
const SYSTEM_GUIDE = "Update Aster and Windows, manage power and your backups, and find help when you need it.";
/** Andrea, 14 Dec: the texts he chose, section by section. */
const GUIDE_BY_CATEGORY: Partial<Record<Category, Omit<GuideStep, "target">>> = {
  appearance: { title: "Make it yours", text: "Choose how Aster looks. You can also manage tabs, the clock, trailers, the screensaver and news." },
  video: { title: "Video", text: "From here you can change your PC's video settings and your GPU's technologies (if Aster supports it)." },
  audio: { title: "Audio", text: "Adjust Aster's sounds and your PC's audio devices." },
  devices: { title: "Devices", text: "Manage the connected controllers, add new ones and install their drivers." },
  library: { title: "Library", text: "From here you manage the list of your local games and decide when to sync the libraries of your connected stores." },
  gaming: { title: "Gaming Mode", text: "From this menu you can manage all the settings of Aster's Gaming Mode." },
  artwork: { title: "Artwork", text: "Choose the shape of your game covers and which badges appear on them. You can also download missing artwork." },
  gameThemes: { title: "Game themes", text: "Remember the short jingle when you opened a game on GameCube or Wii? In Aster that's a soundbite. You can find and download themes and soundbites for several supported games at once." },
  system: { title: "System", text: SYSTEM_GUIDE },
};
const SETTINGS_GUIDE = SHOWN_CATEGORIES.flatMap(([category, label]): (GuideStep & { category: Category })[] => [{
  ...(GUIDE_BY_CATEGORY[category] ?? { title: label, text: settingHelpText(`category-${category}`, false) }),
  category, target: `settings-${category}`,
}, ...category === "library" ? [{
  category, target: "settings-accounts", title: "Accounts",
  text: "Here you can manage sign-ins for all stores and other services connected to Aster.",
}] : []]);
type Zone = "categories" | "rows";

const SOURCES: [Exclude<Source, "custom">, string][] = [
  ["steam", "Steam"], ["epic", "Epic Games"], ["gog", "GOG"], ["xbox", "Xbox"], ["ubisoft", "Ubisoft Connect"],
  ["amazon", "Amazon Games"], ["ea", "EA app"], ["battlenet", "Battle.net"],
];
const MODES = [
  ["desktop", "Desktop Mode", "Windows starts at the desktop and Aster opens by itself when Windows starts."],
  ["gaming", "Gaming Mode", "Windows loads the Aster shell instead of the desktop, without the other Windows processes."],
] as const;

function SettingsCategoryIcon({ name }: { name: typeof CATEGORIES[number][2] }) {
  switch (name) {
    case "appearance":
      return <StartupModeIcon gaming={false} />;
    case "gaming":
      return <StartupModeIcon gaming />;
    case "accounts":
    case "center":
    case "system":
      return <svg className="aster-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
        {name === "accounts" && <><circle cx="12" cy="8.5" r="3.8" /><path d="M4.5 20c1.2-3.6 4.1-5.5 7.5-5.5s6.3 1.9 7.5 5.5" /></>}
        {name === "center" && <path d="M4 6h16M4 12h16M4 18h16M8 3.5v5m8 1v5m-6 1v5" />}
        {name === "system" && <><rect x="6" y="6" width="12" height="12" rx="2.2" /><path d="M9.5 3v3m5-3v3m-5 12v3m5-3v3M3 9.5h3m-3 5h3m12-5h3m-3 5h3" /></>}
      </svg>;
    default:
      return <AsterIcon name={name} />;
  }
}

function StartupModeIcon({ gaming }: { gaming: boolean }) {
  return <ModeIcon mode={gaming ? "gaming" : "desktop"} />;
}

/** A cache size people can read: kB under a megabyte, MB above, in the interface language. */
const byteSize = (bytes: number) => new Intl.NumberFormat(locale(), {
  style: "unit", unit: bytes < 1024 ** 2 ? "kilobyte" : "megabyte", unitDisplay: "short", maximumFractionDigits: bytes < 1024 ** 2 ? 0 : 1,
}).format(bytes < 1024 ** 2 ? Math.max(bytes ? 1 : 0, bytes / 1024) : bytes / 1024 ** 2);
const WHERE: { category: Category; zone: Zone; rowId: string | null } = { category: "appearance", zone: "categories", rowId: null };
const WIDGET_NAMES = { activity: "Your game", weather: "Weather", news: "News", music: "Music", audio: "Quick settings", apps: "Apps", notifications: "Notifications", discord: "Discord", steamFriends: "Steam Friends" };
const isAction = (row: Row): row is ActionRow => row.kind !== "group";
const isExternal = (flow: Flow): flow is ExternalStore => EXTERNAL_STORES.some((store) => store.id === flow);

/** Rows whose explanation shows the subtitle preview, with the preference each one changes. */
const CAPTION_PREVIEW: Record<string, "size" | "font" | "color" | "edge" | "background" | "delay"> = {
  "stremio-caption-size": "size", "stremio-caption-font": "font", "stremio-caption-color": "color", "stremio-caption-edge": "edge",
  "stremio-caption-background": "background", "stremio-caption-delay": "delay",
};
const AUTO_SUBTITLES: [CaptionAutoMode, string][] = [
  ["off", "Automatic subtitles off"], ["always", "Automatic subtitles always"], ["foreign", "Only when the audio is in another language"],
];
const CAPTION_SIZES: Record<number, string> = { 85: "Caption size small", 100: "Caption size normal", 120: "Caption size large", 140: "Caption size extra large" };
const CAPTION_FONTS = { sans: "Modern (sans serif)", serif: "Classic (serif)", mono: "Typewriter (monospace)" } as const;
/** cinemaEngine keeps the audio offset within ±5 s. */
const MAX_AUDIO_DELAY = 5;
const percentText = (value: number) => new Intl.NumberFormat(locale(), { style: "percent" }).format(value / 100);
const captionSizeLabel = (size: number) => `${t(CAPTION_SIZES[size])} (${percentText(size)})`;
/** "15 s", "1 min", "1 min 30 s". */
function secondsText(value: number) {
  const minutes = Math.floor(value / 60);
  const seconds = value % 60;
  return [minutes ? t("{n} min", { n: minutes }) : "", seconds || !minutes ? t("{n} s", { n: seconds }) : ""].filter(Boolean).join(" ");
}
/** A signed offset in seconds: "0 s", "+0,25 s", "−1,5 s". */
const offsetText = (value: number, digits: number) =>
  t("{n} s", { n: new Intl.NumberFormat(locale(), { signDisplay: "exceptZero", maximumFractionDigits: digits }).format(Math.abs(value) < 1e-9 ? 0 : value) });
function languageChoiceLabel(value: string) {
  if (value === "original") return cinemaText("Original audio");
  if (value === "system") return cinemaText("App language");
  return playbackLanguageName(value);
}

function changePreference(work: Promise<unknown>) {
  void work.catch((error) => toast(errorText(error), "warn"));
}

export function Settings({ active }: { active: boolean }) {
  const keepPopup = useSurfaceSuspended() || active;
  const padFamily = usePadFamily();
  const padProfile = usePadProfile();
  const seekWithKeys = useInputDevice() === "keys";
  const settings = useStore((state) => state.settings);
  const games = useStore((state) => state.games);
  const emulationPlatforms = useMemo(() => configuredEmulationPlatforms(settings, games), [settings, games]);
  const version = useStore((state) => state.version);
  const update = useStore((state) => state.update);
  const checkingUpdate = useStore((state) => state.checkingUpdate);
  const signInAsk = useStore((state) => state.signInAsk);
  const accounts = useStore((state) => state.accounts);
  const widgetAvailable = useWidgetAvailability();
  const route = useSettingsRoute((state) => state.request);
  const activeView = useStore((state) => state.view);
  const [category, setCategory] = useState<Category>(WHERE.category);
  // Open the categories covered by the guide in sidebar order.
  const guide = useFirstVisit("settings");
  useEffect(() => {
    if (active && !guide.complete) setCategory(SETTINGS_GUIDE[Math.min(guide.index, SETTINGS_GUIDE.length - 1)].category);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, guide.complete]);
  // Account sign-in lives inside General. Both directions share the same opaque page.
  const categoryPanel = useScreenEntry<HTMLDivElement>(category === "accounts" ? "library" : category);
  const device = useDeviceControls(active && (category === "audio" || category === "video"), category === "audio");
  const nvidia = useNvidiaControls(active && category === "video");
  const radeon = useRadeonControls(active && category === "video");
  const [, refreshCacheControls] = useState(0);
  const notificationRows = useNotificationSettingsRows();
  const [zone, setZone] = useState<Zone>(WHERE.zone);
  const [rowId, setRowId] = useState(WHERE.rowId);
  // E94 «Controllo dell'audio di Aster»: no game or emulator can take the audio output for itself.
  const [audioControl, setAudioControl] = useState(true);
  const changingAudioControl = useRef(false);
  useEffect(() => { if (isTauri) void invoke<boolean>("audio_control_enabled").then(setAudioControl).catch(() => {}); }, []);
  const changeAudioControl = async (on: boolean) => {
    if (changingAudioControl.current) return;
    changingAudioControl.current = true;
    try {
      const next = await invoke<boolean>("set_audio_control", { on });
      if (!on && !next) prepareControlFeedback(list.current?.querySelector('[data-setting="aster-audio-control"]') ?? null, "a")?.();
      setAudioControl(next);
    } catch (error) {
      void invoke<boolean>("audio_control_enabled").then(setAudioControl).catch(() => {});
      toast(errorText(error), "warn");
    } finally {
      changingAudioControl.current = false;
    }
  };
  const [searchQuery, setSearchQuery] = useState<string | null>(null);
  const powerControls = usePowerControls(isTauri && active && (category === "system" || searchQuery !== null));
  const [searchPrompt, setSearchPrompt] = useState(false);
  const [openChoice, setOpenChoice] = useState<string | null>(null);
  const [choiceFocus, setChoiceFocus] = useState("");
  const [flow, updateFlow] = useState<Flow>(null);
  const controllerDriverRows = useControllerDriverRows();
  const asterRelease = useAsterUpdate((state) => state.phase === "available" || state.phase === "installed" ? state.release : null);
  const [iidbConnected, setIidbConnected] = useState(false);
  const [retroConnected, setRetroConnected] = useState(false);
  const editingKeys = flow === "iidbKey" || flow === "retroAchievements";
  useEffect(() => {
    if (!active || !isTauri || editingKeys) return;
    let live = true;
    void invoke<string[]>("artwork_provider_keys").then(keys => {
      if (live) setIidbConnected(Array.isArray(keys) && keys.includes("iidb:key"));
    }).catch(() => { if (live) setIidbConnected(false); });
    void achievementLinks().then(status => {
      if (live) setRetroConnected(!!status.retroKeySaved);
    }).catch(() => { if (live) setRetroConnected(false); });
    return () => { live = false; };
  }, [active, editingKeys]);
  const setFlow = (next: Flow) => {
    if (next === flow) return;
    // Andrea, 9 Dec (139): a pop-up over Settings fades in and out on its own. The page transition under it
    // faded and shrank the whole of Settings first, which read as a flash before the pop-up appeared.
    if (POPUP_FLOWS.has(next) || POPUP_FLOWS.has(flow)) updateFlow(next);
    else transitionSettings(() => updateFlow(next), "page");
  };
  const [startupChoice, setStartupChoice] = useState<typeof MODES[number]>(MODES[0]);
  const [gameFolderId, setGameFolderId] = useState("");
  const gameFolders = useLinkedFolders(active && category === "library");
  const [backupAction, setBackupAction] = useState<"create" | "restore">("create");
  const [emulatorEntry, setEmulatorEntry] = useState<import("../components/EmulatorProfiles").EmulatorEntry>("presets");
  const openEmulator = (entry: typeof emulatorEntry) => { setEmulatorEntry(entry); setFlow("emulators"); };
  const [graphicsProfile, setGraphicsProfile] = useState<string>();
  // Andrea, 10 Dec (E83): «Emulator settings» in the emulator's pop-up opens its graphics and audio; B comes back to the pop-up.
  const [graphicsFromCard, setGraphicsFromCard] = useState(false);
  const [emulatorUpdate, setEmulatorUpdate] = useState<{ id: string; result?: EmulatorMaintenance; working?: boolean }>();
  const [coreRequest, setCoreRequest] = useState<{ id: string; executable: string; apply: () => void }>();
  const openEmulationGraphics = (profileId?: string) => {
    setGraphicsProfile(profileId);
    if (profileId) setEmulatorEntry({ profile: profileId, focusGraphics: true });
    updateFlow("emulationGraphics");
  };
  const [selectedMusicFolder, setSelectedMusicFolder] = useState<string>();
  const [selectedEmulator, setSelectedEmulator] = useState<string>();
  const [editingVolume, setEditingVolume] = useState<string | null>(null);
  const [external, setExternal] = useState<Partial<Record<ExternalStore, ExternalStoreState>>>({});
  const [linked, setLinked] = useState(false);
  const [spotifyLinked, setSpotifyLinked] = useState(false);
  const youtubeLinked = useServiceLinks((state) => state.youtubeMusic);
  const [spotifyQuality, setSpotifyQuality] = useState<SpotifyQuality>(defaultSpotifyQuality);
  const spotifyQualitySave = useRef(Promise.resolve());
  const [spotifyProfileAvailable, setSpotifyProfileAvailable] = useState(false);
  const [spotifyReceiverLinked, setSpotifyReceiverLinked] = useState(false);
  const youtubeTool = useYouTubeTool(active && category === "gameThemes" && isTauri);
  const mode = useRuntimeMode((state) => state.mode);
  // Read for the search too: its results show these rows from any category.
  const startupShown = active && (category === "gaming" || searchQuery !== null);
  const startupMode = useWindowsStartupMode(startupShown, !!settings?.aster?.gamingModeDefault);
  const [autoLogon, setAutoLogon] = useState<{ enabled: boolean; managedByAster: boolean; otherUser: string | null; account: string; passwordlessPolicy: boolean } | null>(null);
  const savingAutoLogon = useRef(false);
  const refreshAutoLogon = useCallback(() => {
    if (!isTauri) return;
    void invoke<{ enabled: boolean; managedByAster: boolean; otherUser: string | null; account: string; passwordlessPolicy: boolean }>("windows_autologon_status")
      .then(setAutoLogon)
      .catch(() => {});
  }, []);
  useEffect(() => {
    if (startupShown) refreshAutoLogon();
  }, [startupShown, refreshAutoLogon]);
  const changeAutoLogon = async (enabled: boolean) => {
    if (savingAutoLogon.current) return;
    savingAutoLogon.current = true;
    try {
      if (isTauri) {
        const next = await invoke<{ enabled: boolean; managedByAster: boolean; otherUser: string | null; account: string; passwordlessPolicy: boolean }>("windows_autologon_set", { enabled });
        setAutoLogon(next);
      } else {
        setAutoLogon((prev) => ({ enabled, managedByAster: enabled, otherUser: null, account: prev?.account || "Windows", passwordlessPolicy: false }));
      }
      if (enabled && !useStore.getState().settings?.aster?.gamingLockOnExit) {
        void patchAster({ gamingLockOnExit: true }).catch(() => {});
      }
      toast(t(enabled ? "Windows automatic sign-in enabled" : "Windows automatic sign-in disabled"), "good");
    } catch (error) {
      refreshAutoLogon();
      toast(errorText(error), "warn");
    } finally {
      savingAutoLogon.current = false;
    }
  };
  // Aster in this user's startup list in Windows: how it opens with the PC in Desktop Mode.
  const [startupEntry, setStartupEntry] = useState(false);
  const readStartupEntry = () => void api.getAutostart().then(setStartupEntry, () => {});
  useEffect(() => { if (startupShown) readStartupEntry(); }, [startupShown]);
  const canQuit = canQuitAster(mode);
  const pendingPower = systemActions.find(([action, { id }]) => id === flow && (action !== "quit" || canQuit))?.[0];
  useEffect(() => {
    if (flow === "system-quit" && !canQuit) updateFlow(null);
  }, [flow, canQuit]);
  const display = useDisplayControls(active && category === "video" && isTauri);
  const savingDefault = useRef(false);
  const exportingDiagnostics = useRef(false);
  const categoryList = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [previewFocusPending, setPreviewFocusPending] = useState(false);
  const prefs = settings?.aster;
  const hasEmulationLibrary = !!prefs?.emulatorProfiles?.length || emulationPlatforms.length > 0;
  const themeEffects = gameThemeEffects(prefs);
  useEffect(() => {
    if (!active || zone !== "rows" || rowId !== editingVolume) setEditingVolume(null);
  }, [active, category, zone, rowId, editingVolume]);
  const closeFlow = () => setFlow(null);
  const [musicImport, setMusicImport] = useState<string | null>(null);
  const [emulationSearchFolder, setEmulationSearchFolder] = useState<string>();
  // Request 104: the controllers connected now, at the top of Devices.
  const devices = useConnectedControllers(active && category === "devices");
  const [unpairing, setUnpairing] = useState<ConnectedController | null>(null);
  const internet = useNetworks(active && category === "system");
  const [chosenNetwork, setChosenNetwork] = useState<Network>();
  const wifi = internet.status?.wifi;
  const networks = internet.status?.networks ?? [];
  // An adapter that is turning on or off is in no list for a moment: its page stays with what it last said.
  const openNetwork = networks.find((network) => network.id === chosenNetwork?.id) ?? chosenNetwork;
  const switchWifi = (on: boolean) => {
    internet.setStatus((status) => status?.wifi ? { ...status, wifi: { ...status.wifi, on } } : status);
    void api.networkWifi(on).catch((error) => toast(errorText(error), "warn")).finally(internet.refresh);
  };
  // Batches with a scope choice ask it when opened from their Settings row.
  // reopened from a running or finished batch, they show it as it is.
  const [batchScope, setBatchScope] = useState<{ origin?: ActivityOrigin } | null>(null);
  const openBatchFlow = (id: BatchId) => {
    const [, setting] = batchRoutes[id];
    const row = list.current?.querySelector(`button[data-setting="${setting}"]`);
    if (id === "artistSearch" || id === "refreshMusic") {
      if (!folders.length) { setFlow("musicFolder"); return; }
      startMusicLibraryRefresh(id, folders, activityOrigin(row));
    } else {
      const origin = activityOrigin(row?.querySelector(":scope > .aster-settings-copy > .shortcut-glyph") ?? null);
      if (id === "gameThemesStream" || id === "gameThemesDownload" || id === "gameSoundbitesDownload" || id === "curtainBackgrounds" || id === "texturesDownload") {
        setBatchScope({ origin });
      } else {
        const variants = { coverVertical: "vertical", coverSquare: "square", missingLogos: "logo", missingBackgrounds: "hero" } as const;
        if (id !== "coverSquare" && !settings?.steamgriddbKey?.trim()) { setFlow("artworkSources"); return; }
        startCoverBatch(variants[id], false, undefined, origin);
      }
    }
    setFlow(id);
  };
  useEffect(() => {
    if (activeView !== "settings" && flow && (flow in batchRoutes || flow === "windowsUpdate" ||
      flow === "emulationLibrarySetup" || flow === "emulationFolderSearch" || flow === "emulationAddPlatform" ||
      flow === "emulationOffer" || flow === "emulationLibraryRemove" || flow === "disableAudioControl")) setFlow(null);
  }, [activeView, flow]);

  // Leaving Settings (the navigation opened over the search keyboard, a power confirmation or a choice list)
  // closes what was open on it: the keyboard stayed over the next screen holding the pad, and a Shutdown
  // confirmation came back by itself on the next visit.
  useEffect(() => {
    if (activeView === "settings") return;
    setSearchPrompt(false);
    setOpenChoice(null);
    setEditingVolume(null);
    if (pendingPower) setFlow(null);
  }, [activeView, pendingPower]);

  useEffect(() => void Object.assign(WHERE, { category, zone, rowId }), [category, zone, rowId]);
  useEffect(() => {
    if (!active || !route) return;
    setCategory(route.category);
    setZone(route.rowId || route.category === "accounts" ? "rows" : "categories");
    setSearchQuery(null);
    setRowId(route.rowId ?? null);
    setBatchScope(null);
    // The texture pack being downloaded, opened from the RS menu, lands on the panel that shows it.
    const consoleOffer = useSettingsRoute.getState().consoleOffer;
    if (consoleOffer) useSettingsRoute.setState({ consoleOffer: false });
    setFlow(consoleOffer ? "emulationOffer" : route.batch && useBatchQueue.getState().jobs[route.batch] ? route.batch : route.rowId === "emulation-textures-manage" ? "emulationTextures" : route.rowId === "aster-update" ? "asterUpdate" : null);
    useSettingsRoute.setState({ request: null });
  }, [active, route]);
  useEffect(() => {
    if (activeView !== "settings" && !route && useSettingsRoute.getState().origin) useSettingsRoute.setState({ origin: null });
  }, [activeView, route]);
  useEaConnection(active && category === "accounts" && flow !== "ea", status => setExternal(previous => ({ ...previous, ea: status })));
  useEffect(() => {
    if (!active || category !== "accounts" || flow) return;
    let live = true;
    const previous = useStore.getState().accounts;
    void api.accountsStatus().then((next) => {
      if (live && useStore.getState().accounts === previous) useStore.setState({ accounts: next });
    }, () => {});
    void stremioStatus().then(({ linked: next }) => { if (live) setLinked(next); }, () => {});
    for (const { id } of EXTERNAL_STORES) {
      if (id === "ea") continue;
      void externalStoreStatus(id).then((status) => {
        if (live) setExternal((previous) => ({ ...previous, [id]: status }));
      }, () => {});
    }
    return () => { live = false; };
  }, [active, category, flow]);
  useEffect(() => {
    if (!active || category !== "accounts") return;
    let live = true;
    let pending = false;
    const refresh = async () => {
      if (pending || document.hidden) return;
      pending = true;
      try {
        const [status, profile] = await Promise.all([spotifyConnectStatus(), spotifyProfileStatus().catch(() => null)]);
        if (!live) return;
        if (status) {
          setSpotifyLinked(status.state === "connected");
          setSpotifyReceiverLinked(status.state === "connected");
        }
        if (profile) setSpotifyProfileAvailable(profile.configured || profile.linked);
      } finally { pending = false; }
    };
    refresh();
    const timer = window.setInterval(refresh, 1500);
    return () => { live = false; window.clearInterval(timer); };
  }, [active, category]);
  useEffect(() => {
    if (!active || category !== "music") return;
    let live = true;
    const pending = spotifyQualitySave.current;
    void pending.then(() => spotifyConnectQuality()).then((quality) => {
      if (live && pending === spotifyQualitySave.current) setSpotifyQuality(quality);
    }).catch(() => {});
    return () => { live = false; };
  }, [active, category]);
  const changeSpotifyQuality = (value: string) => {
    if (value !== "medium" && value !== "high" && value !== "veryHigh") return;
    spotifyQualitySave.current = spotifyQualitySave.current.then(async () => {
      setSpotifyQuality(await spotifyConnectQuality(value));
    }).catch(() => toast(t("Could not save Spotify audio quality"), "warn"));
  };
  useEffect(() => {
    if (!signInAsk) return;
    setSearchQuery(null);
    setCategory("accounts");
    setZone("rows");
    setRowId(`acc-${signInAsk}`);
    setFlow(signInAsk);
    useStore.setState({ signInAsk: null });
  }, [signInAsk]);
  // Reset before useScrollFocus aligns a direct link to a row below the fold.
  useLayoutEffect(() => { list.current?.scrollTo({ top: 0, behavior: "instant" }); }, [category]);
  const scrollSelection = active && !document.documentElement.hasAttribute("data-pointer-navigation");
  useScrollFocus(categoryList, category, { enabled: scrollSelection && zone === "categories" });
  useScrollFocus(list, `${category}:${rowId ?? ""}`, { enabled: scrollSelection && zone === "rows" && !openChoice });
  // The retained view can regain browser focus on the sidebar while the preview closes.
  useLayoutEffect(() => {
    if (!previewFocusPending) return;
    if (route) {
      if (route.category !== "appearance" || route.rowId !== "ambient") setPreviewFocusPending(false);
      return;
    }
    const target = active && !flow && !signInAsk && !openChoice && !display.pending
      ? list.current?.querySelector<HTMLButtonElement>('button[data-setting="ambient"]')
      : null;
    if (!target) { setPreviewFocusPending(false); return; }
    let frame = 0;
    const until = performance.now() + 450;
    const restore = () => {
      if (target.isConnected) {
        target.focus({ preventScroll: true });
        if (document.activeElement === target) {
          setRowId("ambient");
          setZone("rows");
        } else if (performance.now() < until) {
          frame = window.requestAnimationFrame(restore);
          return;
        }
      }
      setPreviewFocusPending(false);
    };
    restore();
    return () => window.cancelAnimationFrame(frame);
  }, [active, display.pending, flow, openChoice, previewFocusPending, route, signInAsk]);
  useEffect(() => {
    if (!active || flow || route || signInAsk || openChoice || display.pending || previewFocusPending) return;
    let frame = window.requestAnimationFrame(() => {
      const viewport = zone === "categories" ? categoryList.current : list.current;
      const selected = viewport?.querySelector<HTMLElement>(".is-focused");
      const target = selected?.matches("button,input") ? selected : selected?.querySelector<HTMLElement>("button,input");
      if (!target) return;
      const prior = document.activeElement;
      const until = performance.now() + 450;
      const syncFocus = () => {
        if (document.activeElement !== prior || !target.isConnected) return;
        target.focus({ preventScroll: true });
        if (document.activeElement !== target && performance.now() < until) frame = window.requestAnimationFrame(syncFocus);
      };
      syncFocus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [active, category, display.pending, flow, openChoice, previewFocusPending, rowId, route, signInAsk, zone]);

  if (!settings) return null;
  const patch = (change: Partial<StoredSettings>) => saveSettings(change);
  const set = (change: Partial<NonNullable<StoredSettings["aster"]>>) => changePreference(patchAster(change));
  const setInterfaceMusic = (change: Partial<InterfaceMusicSettings>) => changePreference(persistInterfaceMusic(change));
  const interfaceMusic = prefs?.interfaceMusic;
  const startAt = Math.max(0, Math.min(60, Number(interfaceMusic?.start) || 0));
  const themeSelected = themeChoice(prefs?.theme ?? "dark");
  const accentSelected = accentChoice(prefs?.accent ?? DEFAULT_ACCENT);
  const timeIndex = Math.max(0, TIME_FORMATS.findIndex(([format]) => format === prefs?.timeFormat));
  const dateIndex = Math.max(0, DATE_FORMATS.findIndex(([format]) => format === prefs?.dateFormat));
  const hidden = games.filter((game) => game.hidden);
  const installedCount = games.filter((game) => game.installed && game.kind !== "app" && /^[a-z]:/i.test(game.installDir ?? "")).length;
  const folders = musicFolders(prefs);
  const managedFolder = folders.find(folder => folder.id === selectedMusicFolder);
  const managedEmulator = prefs?.emulatorProfiles?.find((profile) => profile.id === selectedEmulator);
  const steam = accounts?.steam;
  const seek = prefs?.cinemaSeekSeconds ?? 15;
  const shoulderSeek = prefs?.cinemaShoulderSeekSeconds ?? 30;
  const torrentProfile = prefs?.cinemaTorrentProfile ?? "ultra";
  const savedCaptions = prefs?.cinemaCaptions;
  const captions = cinemaCaptions(savedCaptions);
  const autoSubtitles = captionAutoMode(savedCaptions);
  const setCaptions = (change: Partial<NonNullable<StoredSettings["aster"]>["cinemaCaptions"]>) =>
    set({ cinemaCaptions: { ...cinemaCaptions(useStore.getState().settings?.aster?.cinemaCaptions), ...change } });
  const engine = useCinemaEngine();
  const setEngine = (change: Partial<CinemaEngineSettings>) => changePreference(saveCinemaEngine(change));
  const choice = <T extends string | number>(
    id: string, label: string, selected: T, options: readonly (readonly [T, React.ReactNode])[], choose: (value: T) => void,
  ): ActionRow => ({ kind: "button", id, label, run: () => {}, choices: {
    selected: String(selected), options: options.map(([key, label]) => ({ id: String(key), label })),
    choose: (value) => {
      const item = options.find(([key]) => String(key) === value);
      if (item) choose(item[0]);
    },
  } });
  const deviceLevel = (id: string, label: string, channel: Parameters<typeof device.setLevel>[0], value?: number | null): ActionRow[] => value == null ? [] : [{
    kind: "slider", id, label: t(label), value, set: (next) => device.setLevel(channel, next),
    adjust: (direction) => device.setLevel(channel, direction, true),
  }];
  const audioDevice = (kind: "output" | "input"): ActionRow[] => {
    const endpoints = kind === "output" ? device.audio?.outputs : device.audio?.inputs;
    const selected = kind === "output" ? device.audio?.currentOutput : device.audio?.currentInput;
    return endpoints?.length ? [choice(`audio-${kind}`, t(kind === "output" ? "Audio output" : "Audio input"),
      selected ?? "", endpoints.map(({ id, name }) => [id, name]), (id) => device.selectAudio(kind, id))] : [];
  };

  // Gaming Mode is registered with Windows sign-in, Desktop Mode is the startup entry: what is there now decides
  // the switch, so whoever already had Gaming Mode keeps it on and everyone else starts with it off.
  const startup: StartupChoice = startupMode.enabled ? "gaming" : startupEntry ? "desktop" : "off";
  async function setStartup(choice: StartupChoice) {
    if (savingDefault.current) return;
    savingDefault.current = true;
    try {
      await saveStartupChoice(choice);
    } catch (error) { toast(errorText(error), "warn"); }
    finally { savingDefault.current = false; void startupMode.refresh(); readStartupEntry(); }
  }

  async function saveDiagnostics(folder: string | null) {
    closeFlow();
    if (!folder || exportingDiagnostics.current) return;
    exportingDiagnostics.current = true;
    try {
      const file = await exportAsterDiagnostics(folder);
      toast(t("Diagnostics saved as {file}", { file }), "good");
    } catch {
      toast(t("Could not save the diagnostic report"), "warn");
    } finally {
      exportingDiagnostics.current = false;
    }
  }

  const displayChoices = (id: string, label: string, control: typeof display.resolution): Row[] => control
    ? [choice(id, label, control.value, control.options.map(({ id, label }) => [id, label] as const), control.select)]
    : [];

  const sections: Record<Category, Row[]> = {
    appearance: [
      choice("language", t("Language"), resolveLanguageId(settings.language),
        LANGUAGES.map(({ id, label }) => [id, label] as const),
        (language) => changePreference(patch({ language }))),
      // A player in Québec uses Aster in French and types on QWERTY: the arrangement is chosen apart from the language.
      choice("keyboard-layout", t("On-screen keyboard layout"), KEYBOARD_LAYOUTS.find(([id]) => id === prefs?.keyboardLayout)?.[0] ?? "auto",
        [["auto", t("Automatic")], ...KEYBOARD_LAYOUTS] as const,
        (layout) => set({ keyboardLayout: layout === "auto" ? undefined : layout })),
      { kind: "group", label: t("Appearance") },
      ...appearanceThemes.map(([theme, label]): Row => ({ kind: "button", id: themeChoice(theme), label: t(label), run: () => changePreference(setAsterTheme(theme)) })),
      ...appearanceAccents.map(([label, accent]): Row => ({ kind: "button", id: accentChoice(accent), label: t(label), run: () => set({ accent }) })),
      { kind: "button", id: "tabs", label: t("Manage tabs"), run: () => setFlow("tabs") },
      { kind: "toggle", id: "game-counts", label: t("Show game counts in collections"), value: prefs?.showCollectionCounts !== false,
        set: (showCollectionCounts) => set({ showCollectionCounts }) },
      { kind: "toggle", id: "dim-uninstalled", label: t("Dim games that are not installed"), value: prefs?.dimUninstalled !== false, set: (dimUninstalled) => set({ dimUninstalled }) },
      { kind: "group", label: t("Time, date and weather") },
      choice("time-format", t("Time format"), TIME_FORMATS[timeIndex][0],
        TIME_FORMATS.map(([id, label]) => [id, t(label)] as const), (timeFormat) => set({ timeFormat })),
      { kind: "toggle", id: "show-seconds", label: t("Show seconds"), value: !!prefs?.showSeconds, set: (showSeconds) => set({ showSeconds }) },
      { kind: "toggle", id: "show-date", label: t("Show date next to clock"), value: !!prefs?.showDate, set: (showDate) => set({ showDate }) },
      { kind: "toggle", id: "show-clock-weather", label: t("Show weather next to clock"), value: prefs?.showClockWeather !== false,
        set: (showClockWeather) => set({ showClockWeather }) },
      choice("date-format", t("Date format"), DATE_FORMATS[dateIndex][0],
        DATE_FORMATS.map(([id, label]) => [id, label ? t(label) : dateText(new Date(), id, settings.language || undefined)] as const), (dateFormat) => set({ dateFormat })),
      { kind: "group", label: t("Trailers") },
      { kind: "toggle", id: "trailers", label: t("Trailers on Home"), value: settings.trailers,
        set: (trailers) => changePreference(patch({ trailers })) },
      { kind: "toggle", id: "details-trailer", label: t("Trailers in Game Details"), value: prefs?.showDetailsTrailer !== false,
        set: (showDetailsTrailer) => set({ showDetailsTrailer }) },
      { kind: "group", label: t("Screensaver") },
      { kind: "toggle", id: "ambient", label: t("Enable screensaver"), value: prefs?.ambient !== false, set: (ambient) => set({ ambient }) },
      // Andrea, 9 Dec: how long Aster stays idle before the screensaver shows, from one minute to an hour.
      choice("ambient-delay", t("Show the screensaver after"), SCREENSAVER_MINUTES.includes(Math.round((prefs?.ambientSeconds ?? 60) / 60))
        ? Math.round((prefs?.ambientSeconds ?? 60) / 60) : 1,
        SCREENSAVER_MINUTES.map(minutes => [minutes, minutes === 60 ? t("1 hour") : t(minutes === 1 ? "1 minute" : "{n} minutes", { n: minutes })] as const),
        (minutes) => set({ ambientSeconds: minutes * 60 })),
      // Andrea, 18 Dec: the screensaver's Kids mode is gone, setting and feature.
      { kind: "group", label: t("News") },
      (() => { const news = newsCountryChoice(prefs); return choice("news-country", t("News country"), news.current, news.options, news.choose); })(),
      { kind: "button", id: "news-topics", label: t("News topics"), run: () => setFlow("newsTopics") },
      { kind: "button", id: "news-feeds", label: t("News sources"), run: () => setFlow("newsFeeds") },
      { kind: "group", label: t("Accessibility") },
      // A blind player with NVDA heard nothing of the notices drawn over a game: they are announced unless turned off here.
      { kind: "toggle", id: "read-notices-aloud", label: t("Read notices aloud to screen readers"), value: prefs?.readNoticesAloud !== false,
        set: (readNoticesAloud) => { set({ readNoticesAloud }); api.log("info", `accessibility: read notices aloud=${readNoticesAloud}`); } },
    ],
    library: [
      // Andrea, 23 Dec: first of all, a block of its own.
      { kind: "button", id: "category-accounts", label: t("Accounts"), run: () => {
        setSearchQuery(null);
        setCategory("accounts");
        setZone("rows");
        setRowId("acc-steam");
      } },
      { kind: "group", label: t("Library management") },
      { kind: "button", id: "rescan", label: t("Refresh library"), run: refreshInstalledLibrary },
      { kind: "button", id: "hidden-games", label: t("Hidden games"), value: String(hidden.length), run: () => setFlow("hiddenGames") },
      { kind: "button", id: "installed-games", label: t("Manage installed games"), value: String(installedCount), run: () => setFlow("installedGames") },
      { kind: "group", label: t("Local games") },
      { kind: "button", id: "add", label: t("Add a game manually"), run: () => setFlow("add") },
      { kind: "button", id: "add-game-folder", label: t("Add a folder"), run: () => setFlow("addGameFolder") },
      ...(gameFolders.folders?.length ? [{ kind: "button", id: "sync-game-folders", label: t("Sync all folders"), run: () => changePreference(syncLinkedGameFolders().then(gameFolders.replace)) } as Row] : []),
      ...(gameFolders.folders ?? []).map((folder): Row => ({ kind: "button", id: "game-folder-" + folder.id,
        label: folder.path.split(/[\\/]/).filter(Boolean).at(-1) || folder.path, detail: folder.path,
        value: folder.status === "offline" ? t("Folder unavailable") : t("{n} games", { n: folder.gameCount }),
        run: () => { setGameFolderId(folder.id); setFlow("linkedFolders"); } })),
      ...(gameFolders.failed ? [{ kind: "button", id: "retry-folders", label: t("Could not load synced folders"), run: gameFolders.refresh } as Row] : []),
      { kind: "group", label: t("Automatic library updates at startup") },
      ...SOURCES.flatMap(([id, label]): Row[] => [
        { kind: "toggle", id: `src-${id}`, icon: id, label, value: settings.sources[id],
          set: (value) => changePreference(patch({ sources: { ...settings.sources, [id]: value } }).then(() => rescan(true))) },
        ...(id === "xbox" ? [{
          kind: "toggle", id: "gamepass", icon: "gamepass", label: t("I have a Game Pass subscription"), value: settings.gamePass,
          set: (gamePass: boolean) => changePreference(chooseGamePass(gamePass)),
        } satisfies Row] : []),
      ]),
    ],
    artwork: [
      { kind: "group", label: t("Game covers") },
      // One shape for PC and emulated games (Andrea, 173). Andrea, 10 Dec (E39): a drop-down menu, with the
      // explanation in the help area on the right instead of under the row.
      choice("cover-shape", t("Game cover shape"), prefs?.gameCoverShape === "square" ? "square" : "portrait",
        [["square", t("Square")], ["portrait", t("Vertical / Original")]], (gameCoverShape) => set({ gameCoverShape })),
      { kind: "toggle", id: "cover-store", label: t("Store icon on covers"), value: prefs?.showCoverStore !== false, set: (showCoverStore) => set({ showCoverStore }) },
      { kind: "toggle", id: "cover-favorite", label: t("Favorite badge on covers"), value: prefs?.showCoverFavorite !== false, set: (showCoverFavorite) => set({ showCoverFavorite }) },
      // Andrea, 14 Dec: the SteamGridDB and iiDB keys live in Accounts, under «Other accounts».
      { kind: "group", label: t("Downloads") },
      { kind: "button", id: "refresh-vertical-covers", label: t(coverBatchTitle.vertical),
        detail: settings.steamgriddbKey?.trim() ? undefined : t("Set a SteamGridDB API key first"),
        run: () => openBatchFlow("coverVertical") },
      { kind: "button", id: "refresh-square-covers", label: t(coverBatchTitle.square), run: () => openBatchFlow("coverSquare") },
      { kind: "button", id: "missing-logos", label: t(coverBatchTitle.logo),
        detail: settings.steamgriddbKey?.trim() ? undefined : t("Set a SteamGridDB API key first"),
        run: () => openBatchFlow("missingLogos") },
      { kind: "button", id: "missing-backgrounds", label: t(coverBatchTitle.hero),
        detail: settings.steamgriddbKey?.trim() ? undefined : t("Set a SteamGridDB API key first"),
        run: () => openBatchFlow("missingBackgrounds") },
      { kind: "button", id: "launch-backgrounds", label: t(coverBatchTitle.curtain),
        run: () => openBatchFlow("curtainBackgrounds") },
    ],
    gameThemes: [
      { kind: "toggle", id: "game-theme-home", label: t("Play game themes in Home"), value: prefs?.gameThemeInHome !== false,
        set: (gameThemeInHome) => set({ gameThemeInHome }) },
      { kind: "button", id: "game-themes-stream", label: t(gameThemeBatchTitle.stream), run: () => openBatchFlow("gameThemesStream") },
      { kind: "button", id: "game-themes-unlink", label: t("Remove current associations"), run: () => setFlow("gameThemesUnlink") },
      { kind: "group", label: t("Downloads") },
      { kind: "toggle", id: "game-themes-auto", label: t("Download themes for new games"), value: prefs?.gameThemeAfterInstall === true,
        set: (gameThemeAfterInstall) => set({ gameThemeAfterInstall }) },
      { kind: "button", id: "game-themes-download", label: t(gameThemeBatchTitle.download), run: () => openBatchFlow("gameThemesDownload") },
      { kind: "button", id: "game-soundbites-download", label: t(gameThemeBatchTitle.soundbite), run: () => openBatchFlow("gameSoundbitesDownload") },
      ...(isTauri ? [{ kind: "button", id: "game-themes-delete", label: t("Delete all downloaded game themes"), run: () => setFlow("gameThemesDelete") } as Row] : []),
      ...(isTauri ? [{ kind: "button", id: "game-soundbites-delete", label: t("Delete all downloaded soundbites"), run: () => setFlow("gameSoundbitesDelete") } as Row] : []),
      { kind: "group", label: t("Volume and sound") },
      { kind: "slider", id: "game-theme-volume", label: t("Game theme volume"), value: Math.round(mediaVolume(prefs?.gameThemeVolume)),
        set: (gameThemeVolume) => set({ gameThemeVolume }) },
      { kind: "slider", id: "launch-soundbite-volume", label: t("Launch soundbite volume"), value: Math.round(mediaVolume(prefs?.launchSoundbiteVolume)),
        set: (launchSoundbiteVolume) => set({ launchSoundbiteVolume }) },
      { kind: "toggle", id: "game-theme-mix", label: t("Surround audio (upmix)"), value: themeEffects.surround,
        set: (gameThemeAppMix) => set({ gameThemeAppMix }) },
      { kind: "toggle", id: "game-theme-normalize", label: t("Normalize volume"), value: themeEffects.normalize,
        set: (gameThemeNormalize) => set({ gameThemeNormalize }) },
      ...(isTauri ? [{ kind: "button", id: "game-themes-ytdlp", label: t("Update yt-dlp"), detail: youtubeTool.detail, run: () => setFlow("ytdlpUpdate") } as Row] : []),
    ],
    emulation: [
      // Andrea (173): emulated games follow the games' cover shape, so they have no choice of their own.
      // Andrea, 9 Dec: one section for graphics and audio: graphics, then the audio format as a drop-down,
      // the widescreen patches, every texture pack at once, and the texture pack manager.
      { kind: "group", label: t("Graphics and audio") },
      { kind: "button", id: "emulation-graphics", label: t("Emulation graphics"), value: t(EMULATION_GRAPHICS_PRESETS.find(preset =>
        preset.id === (prefs?.emulation?.graphics ?? DEFAULT_EMULATION_GRAPHICS.graphics))?.name ?? "Sharp"), run: () => openEmulationGraphics() },
      { kind: "button", id: "emulation-audio", label: t("Emulation audio"), run: () => {}, choices: {
        selected: prefs?.emulation?.audioLayout ?? "native",
        options: (["native", ...EMULATION_AUDIO_LAYOUTS] as const).map(id => ({ id, label: t(EMULATION_AUDIO_LABELS[id]) })),
        choose: (id: string) => set({ emulation: { ...DEFAULT_EMULATION_GRAPHICS, roots: [], ...prefs?.emulation,
          audioLayout: id === "native" ? undefined : id as EmulationAudioLayout } }),
      } },
      // Andrea, 10 Dec (E21): no «Apply Widescreen Patches» switch: it was the same choice as «Fill the
      // screen (16:9)» in the graphics, which applies the patches wherever there are some.
      // Shown in the browser preview too (134: Andrea reviews there), with sample packs from emulator.ts.
      { kind: "button", id: "emulation-textures-manage", label: t("Manage Texture Packs"), run: () => setFlow("emulationTextures") },
      { kind: "button", id: "emulation-textures-download", label: t("Download every Texture Pack available for your games"),
        run: () => openBatchFlow("texturesDownload") },
      // Andrea, 21 Dec: no Widescreen Patch download button any more. Aster keeps PCSX2's patches up to date
      // and turns on the Xbox games' patches by itself, in the background, for every game added.
      { kind: "group", label: t("Emulators and ROMs") },
      { kind: "button", id: "emulation-library-setup",
        label: t(hasEmulationLibrary ? "Add new consoles" : "Set up your emulation library"),
        description: hasEmulationLibrary ? t("Scan your existing ROM folders for new consoles.") : undefined,
        run: () => setFlow("emulationLibrarySetup") },
      // Andrea, 10 Dec: «Add a platform», «Emulation game folders» and «Add an emulator manually» removed: they made no sense.

      ...[...(prefs?.emulatorProfiles ?? [])].sort(byEmulatorLabel).map((profile): Row => ({ kind: "button", id: "emulator-profile-" + profile.id,
        // Andrea, 10 Dec (E33, E34): each emulator shows its own icon, as it is, and opens a pop-up.
        leading: <EmulatorMark preset={profile.preset ?? ""} />,
        // Andrea, 10 Dec (E66): only the emulator's name, no path under it.
        label: emulatorProfileLabel(profile), run: () => { setSelectedEmulator(profile.id); setFlow("manageEmulator"); } })),
      // Andrea (E20): like «Automatic library updates at startup», one switch per console set up (all on
      // unless switched off), then «Scan automatically for new consoles» last.
      ...(prefs?.emulation && !prefs.emulation.libraryRemoved ? [
        { kind: "group", label: t("Automatic ROM folder updates at startup") } as Row,
        // Andrea, 10 Dec (E26): the emulation library's updating in one section of its own, «Refresh library» first.
        ...(isTauri ? [{ kind: "button", id: "emulation-library-refresh", label: t("Refresh library"), run: () => void refreshEmulatedLibrary() } as Row] : []),
        // Andrea, 10 Dec (E80): here the consoles' names only, as text, in order of name.
        ...emulationPlatforms.slice().sort((a, b) => t(emulationConsoleName(a)).localeCompare(t(emulationConsoleName(b)), locale()))
          .map((platform): Row => ({ kind: "toggle", id: "emu-auto-" + platform,
          label: t(emulationConsoleName(platform)),
          value: prefs.emulation?.autoRescan?.[platform] !== false,
          set: (value) => set({ emulation: { ...DEFAULT_EMULATION_GRAPHICS, roots: [], ...prefs.emulation,
            autoRescan: { ...prefs.emulation?.autoRescan, [platform]: value } } }) })),
        { kind: "toggle", id: "emu-auto-detect", label: t("Scan automatically for new consoles"),
          description: t("Aster offers to set up a new console when it finds games for it in your ROM folders."),
          value: prefs.emulation.autoDetectConsoles !== false,
          set: (autoDetectConsoles) => set({ emulation: { ...DEFAULT_EMULATION_GRAPHICS, roots: [], ...prefs.emulation, autoDetectConsoles } }) } as Row,
      ] : []),
      // Andrea, 9 Dec (142): the two achievement options in a section of their own, called «Achievements»
      // in Italian too (elsewhere Italian says «Obiettivi»); the other languages keep their own word.
      { kind: "group", label: locale().startsWith("it") ? "Achievements" : t("Achievements") },
      { kind: "button", id: "retro-achievements", label: "RetroAchievements", value: retroConnected ? t("Connected") : undefined, run: () => setFlow("retroAchievements") },
      { kind: "button", id: "rpcs3-trophies", label: t("RPCS3 trophies"), run: () => setFlow("rpcs3Trophies") },
      // Andrea, 10 Dec: «Remove emulation library» last, alone in a section «Advanced» under Achievements.
      ...(isTauri ? [{ kind: "group", label: t("Advanced") } as Row,
        { kind: "button", id: "emulation-library-remove", label: t("Remove emulation library"), run: () => setFlow("emulationLibraryRemove") } as Row] : []),
    ],
    accounts: [
      { kind: "group", label: t("Stores") },
      { kind: "button", id: "acc-steam", icon: "steam", label: "Steam", detail: steam?.connected ? steam.user ?? undefined : undefined,
        value: steam?.connected ? t("Connected") : <PanelRowAction label={t("Connect")} />, run: () => setFlow("steam") },
      { kind: "button", id: "acc-xbox", icon: "xbox", label: "Xbox", detail: accounts?.xboxGamertag ?? undefined,
        value: accounts?.xboxGamertag ? t("Connected") : <PanelRowAction label={t("Connect")} />, run: () => setFlow("xbox") },
      ...EXTERNAL_STORES.map(({ id, name }): Row => {
        const status = external[id];
        const installedLibrary = usesInstalledStoreLibrary(id, status);
        return { kind: "button", id: `acc-${id}`, icon: id, label: name,
          detail: status?.connected || installedLibrary ? undefined : t("Link your library"),
          value: status?.connected ? t("Connected") : installedLibrary ? t("Installed games") : <PanelRowAction label={t("Connect")} />, run: () => setFlow(id) };
      }),
      // Andrea, 14 Dec: one section «Other accounts»: Spotify, Stremio, Discord, SteamGridDB, iiDB, RetroAchievements.
      { kind: "group", label: t("Other accounts") },
      { kind: "button", id: "acc-spotify", icon: "spotify", label: musicProviders.spotify.label, detail: t("Spotify Connect"),
        value: spotifyLinked ? t("Connected") : undefined, run: () => setFlow("spotify") },
      ...(spotifyProfileAvailable ? [
        { kind: "button", id: "acc-spotify-library", label: t("Spotify library"), run: () => setFlow("spotifyLibrary") } as Row,
        ...(!spotifyReceiverLinked ? [{ kind: "button", id: "acc-spotify-playback", label: t("Authorize Spotify playback"), run: () => setFlow("spotifyPlayback") } as Row] : []),
      ] : []),
      { kind: "button", id: "acc-youtubeMusic", icon: "youtubeMusic", label: musicProviders.youtubeMusic.label,
        detail: youtubeLinked ? undefined : t("Sign in with Google"),
        value: youtubeLinked ? t("Connected") : undefined, run: () => setFlow("youtubeMusic") },
      { kind: "button", id: "acc-stremio", icon: "stremio", label: "Stremio", detail: linked ? undefined : t("Sign in with your account"), value: linked ? t("Connected") : undefined, run: () => setFlow("stremio") },
      { kind: "button", id: "acc-discord", icon: "discord", label: "Discord", detail: t("Open Discord Web"),
        value: accounts?.discordLinked ? t("Connected") : prefs?.discordActivated ? t("Discord configured") : undefined,
        run: () => setFlow("discord") },
      { kind: "button", id: "artwork-sources", label: "SteamGridDB", leading: <AsterIcon name="steamgriddb" />,
        value: settings.steamgriddbKey?.trim() ? t("Connected") : undefined, run: () => setFlow("artworkSources") },
      { kind: "button", id: "iidb-key", label: "iiDB", value: iidbConnected ? t("Connected") : undefined, run: () => setFlow("iidbKey") },
      { kind: "button", id: "retro-achievements", label: "RetroAchievements", value: retroConnected ? t("Connected") : undefined, run: () => setFlow("retroAchievements") },
    ],
    music: [
      { kind: "group", label: t("Local music") },
      { kind: "button", id: "music-folder", label: t("Add a folder"), run: () => setFlow("musicFolder") },
      ...folders.map((folder): Row => ({ kind: "button", id: "music-folder-" + folder.id, label: folder.name, detail: folder.path,
        value: prefs?.musicFolder === folder.path ? t("Selected") : undefined,
        run: () => { setSelectedMusicFolder(folder.id); setFlow("manageMusicFolder"); } })),
      { kind: "button", id: "music-refresh", label: t("Refresh music library"),
        run: () => openBatchFlow("refreshMusic") },
      { kind: "group", label: t("Now playing") },
      { kind: "toggle", id: "music-auto-stage", label: t("Open Now playing when a track starts"), value: prefs?.musicAutoStage === true,
        description: t("When you start a track from Music or Spotify, Aster goes to the Now playing screen. Tracks started from the music widget in the Control Center are not affected."),
        set: (musicAutoStage) => set({ musicAutoStage }) },
      { kind: "group", label: t("Audio") },
      choice("music-upmix", t("Surround audio (upmix)"), prefs?.musicAppMix === false ? 2 : prefs?.musicMixChannels ?? 8,
        [[2, t("Stereo")], [6, "5.1"], [8, "7.1"]] as const,
        channels => set({ musicAppMix: channels !== 2, ...(channels !== 2 ? { musicMixChannels: channels } : {}) })),
      { kind: "button", id: "speaker-levels", label: t("Speaker levels"), run: () => setFlow("speakerLevels") },
      { kind: "button", id: "music-equalizer", label: t("Equalizer"), run: () => setFlow("musicEqualizer") },
      { kind: "group", label: musicProviders.spotify.label },
      { kind: "button", id: "spotify-quality", label: t("Spotify audio quality"), run: () => {}, choices: {
        selected: spotifyQuality,
        options: [
          { id: "medium", label: t("Medium audio quality") },
          { id: "high", label: t("High audio quality") },
          { id: "veryHigh", label: t("Very high audio quality") },
        ],
        choose: changeSpotifyQuality,
      } },
      ...(["spotify", "youtubeMusic"] as const).filter((provider) => provider === "spotify" ? spotifyLinked : youtubeLinked).flatMap((provider): Row[] => [
        ...(provider === "youtubeMusic" ? [{ kind: "group", label: musicProviders.youtubeMusic.label } as Row] : []),
        { kind: "toggle", id: provider + "-cache", label: t("Cache the music catalog"), value: providerCatalogCacheEnabled(provider),
          set: (enabled) => { setProviderCatalogCacheEnabled(provider, enabled); refreshCacheControls((v) => v + 1); } },
        { kind: "button", id: provider + "-clear-cache", label: t("Clear catalog cache"), value: byteSize(providerCatalogCacheBytes(provider)), run: () => {
          clearProviderCatalogCache(provider);
          refreshCacheControls((v) => v + 1);
          toast(t("Catalog cache cleared"), "good");
        } },
      ]),
    ],
    cinema: [
      // Andrea, 14 Dec: the first option of Stremio's settings.
      { kind: "button", id: "stremio-sections", label: t("Manage sections"), run: () => setFlow("cinemaSections") },
      { kind: "group", label: t("Stremio playback") },
      choice("seek", t("Skip with {buttons}", { buttons: seekWithKeys ? "←/→" : "◀/▶" }), cinemaSeekIntervals.includes(seek) ? seek : 15,
        cinemaSeekIntervals.map((value) => [value, secondsText(value)] as const), (cinemaSeekSeconds) => set({ cinemaSeekSeconds })),
      choice("shoulder-seek", t("Skip with {buttons}", { buttons: seekWithKeys ? "1/2" : `${padButtonLabel(padFamily, "lb")}/${padButtonLabel(padFamily, "rb")}` }), cinemaShoulderSeekIntervals.includes(shoulderSeek) ? shoulderSeek : 30,
        cinemaShoulderSeekIntervals.map((value) => [value, secondsText(value)] as const), (cinemaShoulderSeekSeconds) => set({ cinemaShoulderSeekSeconds })),
      { kind: "toggle", id: "stremio-backdrop-trailers", label: t("Film and series trailers on Home"),
        value: prefs?.cinemaBackdropTrailers !== false, set: (cinemaBackdropTrailers) => set({ cinemaBackdropTrailers }) },
      { kind: "toggle", id: "stremio-trailer-audio", label: cinemaText("Trailer sound in the Home"),
        value: prefs?.cinemaTrailerAudio !== false, set: (cinemaTrailerAudio) => set({ cinemaTrailerAudio }) },
      { kind: "group", label: t("Stremio languages") },
      choice("stremio-audio-language", t("Audio language"), captions.audio, languagePreferenceOptions(["original", "system"])
        .map((value) => [value, languageChoiceLabel(value)] as const), (audio) => setCaptions({ audio })),
      choice("stremio-subtitle-language", t("Subtitle language"), captions.language, languagePreferenceOptions(["system"])
        .map((value) => [value, languageChoiceLabel(value)] as const), (language) => setCaptions({ language })),
      choice("stremio-auto-subtitles", t("Automatic subtitles"), autoSubtitles, AUTO_SUBTITLES.map(([mode, label]) => [mode, t(label)] as const),
        (automaticMode) => setCaptions({ automaticMode, automatic: automaticMode !== "off" })),
      { kind: "group", label: t("Subtitle appearance") },
      choice("stremio-caption-size", t("Subtitle text size"), captions.size, captionSizes.map((size) => [size, captionSizeLabel(size)] as const),
        (size) => setCaptions({ size })),
      choice("stremio-caption-font", t("Subtitle typeface"), captions.font, captionFonts.map((font) => [font, t(CAPTION_FONTS[font])] as const),
        (font) => setCaptions({ font })),
      choice("stremio-caption-color", t("Subtitle text color"), captions.color, captionColors.map((color) => [color, captionColorLabel(color)] as const),
        (color) => setCaptions({ color })),
      choice("stremio-caption-edge", t("Subtitle text edge"), captions.edge, captionEdges.map((edge) => [edge, captionEdgeLabel(edge)] as const),
        (edge) => setCaptions({ edge })),
      { kind: "slider", id: "stremio-caption-background", label: t("Background behind the text"), value: captions.background,
        scale: { max: 100, step: 5, text: (value: number) => value ? percentText(value) : t("No") },
        set: (value) => setCaptions({ background: captionBackgrounds.reduce((best, option) => Math.abs(option - value) < Math.abs(best - value) ? option : best) }) },
      { kind: "slider", id: "stremio-caption-delay", label: t("Subtitle timing"), value: Math.round((captions.delay + maxCaptionDelay) / captionDelayStep),
        scale: { max: 2 * maxCaptionDelay / captionDelayStep, step: 1, text: (value: number) => offsetText(value * captionDelayStep - maxCaptionDelay, 2) },
        set: (value) => setCaptions({ delay: clampCaptionDelay(value * captionDelayStep - maxCaptionDelay) }) },
      { kind: "group", label: t("Stremio sound") },
      choice("stremio-speakers", t("Speaker setup"), engine.channels,
        [["auto", t("Automatic (as in Windows)")], ["stereo", t("Stereo speakers")], ["5.1", t("5.1 surround")], ["7.1", t("7.1 surround")]], (channels) => setEngine({ channels })),
      choice("stremio-passthrough", t("Audio straight to the AV receiver"), engine.passthrough.join(","),
        [["", t("Passthrough off")], ["ac3,eac3", "Dolby Digital"], ["ac3,eac3,dts", "Dolby Digital · DTS"], ["ac3,eac3,dts,dts-hd,truehd", t("All formats (also TrueHD and DTS-HD)")]],
        (value) => setEngine({ passthrough: value ? value.split(",") as CinemaEngineSettings["passthrough"] : [] })),
      { kind: "toggle", id: "stremio-exclusive", label: cinemaText("Exclusive audio output"), value: engine.exclusive, set: (exclusive) => setEngine({ exclusive }) },
      { kind: "toggle", id: "stremio-night", label: cinemaText("Night mode"), value: engine.nightMode, set: (nightMode) => setEngine({ nightMode }) },
      { kind: "toggle", id: "stremio-dialogue", label: cinemaText("Clearer dialogue"), value: engine.dialogue, set: (dialogue) => setEngine({ dialogue }) },
      { kind: "toggle", id: "stremio-boost", label: t("Volume above 100%"), value: engine.boost, set: (boost) => setEngine({ boost }) },
      { kind: "slider", id: "stremio-audio-delay", label: t("Audio timing"), value: Math.round((engine.audioDelay + MAX_AUDIO_DELAY) / audioDelayStep),
        scale: { max: Math.round(2 * MAX_AUDIO_DELAY / audioDelayStep), step: 1, text: (value: number) => offsetText(value * audioDelayStep - MAX_AUDIO_DELAY, 2) },
        set: (value) => setEngine({ audioDelay: Math.round((value * audioDelayStep - MAX_AUDIO_DELAY) * 100) / 100 }) },
      { kind: "group", label: t("Stremio picture") },
      choice("stremio-engine", t("Video player"), engine.engine, [["mpv", t("Native (recommended)")], ["web", t("Web (for compatibility)")]], (value) => setEngine({ engine: value })),
      choice("stremio-hwdec", t("Decoding on the graphics card"), engine.hwdec,
        [["auto-safe", t("Automatic (recommended)")], ["auto-copy", t("Compatible mode")], ["no", t("Off (processor only)")]], (hwdec) => setEngine({ hwdec })),
      choice("stremio-hdr", t("HDR movies"), engine.hdr, [["auto", t("Keep HDR on HDR displays")], ["tonemap", t("Always convert to SDR")]], (hdr) => setEngine({ hdr })),
      choice("stremio-quality", t("Picture quality"), engine.quality,
        [["balanced", t("Balanced picture")], ["high", t("High (needs a powerful graphics card)")]], (quality) => setEngine({ quality })),
      { kind: "toggle", id: "stremio-smooth", label: t("Smoother camera pans"), value: engine.smoothMotion, set: (smoothMotion) => setEngine({ smoothMotion }) },
      choice("stremio-deinterlace", t("Remove interlacing lines"), engine.deinterlace,
        [["auto", t("Automatic deinterlacing")], ["yes", t("Always deinterlace")], ["no", t("Never deinterlace")]], (deinterlace) => setEngine({ deinterlace })),
      { kind: "group", label: t("Downloads and network") },
      choice("stremio-cache", t("Stream read-ahead"), engine.cacheSeconds, ([30, 60, 120, 300] as const)
        .map((value) => [value, value === 120 ? t("{value} (default)", { value: secondsText(value) }) : secondsText(value)] as const),
        (cacheSeconds) => setEngine({ cacheSeconds })),
      ...(cinemaDownloadsAvailable ? [
        choice("torrent-profile", t("Torrent download speed"), torrentProfile, [
          ["balanced", t("Balanced speed")], ["fast", t("Fast speed")], ["ultra", t("Maximum speed")],
        ], (cinemaTorrentProfile) => set({ cinemaTorrentProfile })),
        { kind: "button", id: "cinema-folder", label: t("Folder for downloads"),
          detail: prefs?.cinemaDownloadFolder, run: () => setFlow("cinemaFolder") } as Row,
        choice("cinema-download-sort", t("Download order"), prefs?.cinemaDownloadSort ?? "date",
          [["date", cinemaText("Download date")], ["title", cinemaText("Title")], ["year", cinemaText("Release year")]], (cinemaDownloadSort) => set({ cinemaDownloadSort })),
      ] : []),
    ],
    audio: [
      { kind: "toggle", id: "sounds", label: t("Interface sounds"), value: settings.sounds, set: (sounds) => changePreference(patch({ sounds })) },
      { kind: "slider", id: "interface-sounds-volume", label: t("Interface sounds volume"), value: prefs?.interfaceSoundsVolume ?? DEFAULT_SOUND_VOLUME,
        set: (interfaceSoundsVolume) => set({ interfaceSoundsVolume }) },
      { kind: "toggle", id: "interface-music", label: t("Background music"), value: interfaceMusic?.enabled !== false,
        set: (enabled) => setInterfaceMusic({ enabled }) },
      { kind: "slider", id: "background-music-volume", label: t("Background music volume"), value: soundtrackVolume(interfaceMusic?.volume),
        set: (volume) => setInterfaceMusic({ volume }) },
      { kind: "button", id: "background-music-track", label: t("Choose a track"), value: interfaceMusic?.track?.title ?? t("Quiet Light"),
        run: () => setFlow("interfaceTrack") },
      { kind: "toggle", id: "background-music-surround", label: t("7.1 surround for background music"), value: interfaceMusic?.surround !== false,
        set: (surround) => setInterfaceMusic({ surround }) },
      ...(interfaceMusic?.track ? [
        { kind: "slider", id: "background-music-start", label: t("Starts at"), value: startAt,
          scale: { max: 60, step: 1, text: (value: number) => t("{n} s", { n: value }) },
          set: (start: number) => setInterfaceMusic({ start }) },
        { kind: "button", id: "background-music-restore", label: t("Use Quiet Light"),
          run: () => { setRowId("background-music-track"); setInterfaceMusic({ track: undefined, start: 0 }); } },
      ] as ActionRow[] : []),
      { kind: "group", label: t("Audio devices") },
      ...audioDevice("output"),
      ...(device.audio?.spatial ? [choice("spatial-audio", t("Spatial audio"), device.audio.spatial.selected,
        device.audio.spatial.options.map(({ id, label }) => [id, t(label)] as const), device.selectSpatialAudio)] : []),
      ...deviceLevel("system-output-volume", "Output volume", "volume", device.quick?.volume),
      ...audioDevice("input"),
      ...deviceLevel("system-microphone-volume", "Microphone level", "microphone", device.audio?.microphone),
      { kind: "button", id: "speakers", label: t("Test speakers"), run: () => setFlow("speakers") },
      ...(isTauri ? [{ kind: "toggle", id: "aster-audio-control", label: t("Aster audio control"), value: audioControl,
        set: (on: boolean) => {
          if (changingAudioControl.current) return;
          if (on) void changeAudioControl(true);
          else setFlow("disableAudioControl");
        } } as ActionRow] : []),
    ],
    video: [
      ...deviceLevel("display-brightness", "Brightness", "brightness", device.quick?.brightness),
      ...displayChoices("display-output", t("Show Aster and games on"), display.output),
      // Andrea, 22 Dec: as Steam's Big Picture does. Only with a screen chosen above: «Primary display» is main already.
      ...(display.output && display.output.value !== "primary" ? [{ kind: "toggle", id: "display-output-main", label: t("Make it the main display in Gaming Mode"),
        value: prefs?.outputMainInGaming === true, set: (outputMainInGaming: boolean) => set({ outputMainInGaming }) } as Row] : []),
      ...displayChoices("display-monitor", t("Display"), display.monitor),
      ...displayChoices("resolution", t("Display resolution"), display.resolution),
      ...displayChoices("refresh-rate", t("Refresh rate"), display.refresh),
      ...(display.hdr ? [{ kind: "toggle", id: "hdr", label: "HDR", value: display.hdr.enabled, set: display.hdr.set } as Row] : []),
      ...(nvidia.length ? [{ kind: "group", label: "NVIDIA" } as const, ...nvidia.map((control): Row => control.toggle
        ? { kind: "toggle", id: control.id, label: control.label, value: control.value === "1", set: (next) => control.select(next ? "1" : "0") }
        : choice(control.id, control.label, control.value, control.options.map(option => [option.id, option.label] as const), control.select))] : []),
      ...(radeon.length ? [{ kind: "group", label: "AMD Radeon" } as const, ...radeon] : []),
    ],
    center: [
      { kind: "group", label: t("Widgets") },
      ...DEFAULT_WIDGETS.filter(widgetAvailable).map((id): ActionRow => {
        const widgets = visibleWidgets(prefs?.widgets, prefs?.widgetsVersion);
        return { kind: "toggle", id: "widget-" + id, label: t(WIDGET_NAMES[id]), value: widgets.includes(id),
          set: (enabled) => set({ widgets: enabled ? [...widgets, id] : widgets.filter((item) => item !== id), widgetsVersion: widgetSettingsVersion }) };
      }),
      { kind: "group", label: t("Notifications") },
      ...notificationRows.flatMap((item): Row[] => {
        const preference = item.choice;
        return [
          ...(item.sectionTitle ? [{ kind: "group", label: item.sectionTitle } as const] : []),
          item.slider ? { kind: "slider", id: "notice-" + item.id, label: item.label, ...item.slider }
            : item.toggle ? { kind: "toggle", id: "notice-" + item.id, label: item.label, ...item.toggle }
            : { kind: "button", id: "notice-" + item.id, label: item.label, run: item.run ?? (() => {}),
            choices: preference ? { selected: preference.value, options: [...preference.options], choose: preference.onSelect } : undefined },
        ];
      }),
      { kind: "group", label: t("Weather") },
      { kind: "button", id: "weather", label: t("Weather location"), detail: prefs?.weatherPlace?.name ?? prefs?.weatherCity, run: () => setFlow("weather") },
      choice("weather-units", t("Weather units"), prefs?.weatherImperial ? "fahrenheit" : "celsius",
        [["celsius", "°C"], ["fahrenheit", "°F"]], (unit) => set({ weatherImperial: unit === "fahrenheit" })),
    ],
    gaming: [
      ...(mode?.canSwitch ? [
        { kind: "group", label: t("Current session") },
        { kind: "button", id: "gaming-switch", label: t(mode.active ? "Switch to Desktop Mode" : "Switch to Gaming Mode"),
          destination: mode.active ? "desktop" : "gaming",
          leading: <ModeIcon mode={mode.active ? "desktop" : "gaming"} />,
          run: () => requestShellPowerAction(mode.active ? "desktop" : "fullscreen") },
      ] as Row[] : []),
      { kind: "group", label: t("Mode at Windows sign-in") },
      // Turned on, Aster opens as an ordinary program (Desktop Mode) until Gaming Mode is chosen below;
      // turned off, neither mode starts it.
      { kind: "toggle", id: "startup-open", label: t("Open Aster when the PC starts"), value: startup !== "off",
        set: (open) => { if (!startupMode.reading) void setStartup(open ? "desktop" : "off"); } },
      ...MODES.map((option): Row => ({ kind: "button", id: `mode-${option[0]}`, label: t(option[1]), mode: option[0],
        run: () => {
          if (savingDefault.current || startup === "off" || (!startupMode.failed && option[0] === startup)) return;
          setStartupChoice(option);
          setFlow("startupMode");
        } })),
      { kind: "group", label: t("Windows sign-in") },
      { kind: "toggle", id: "gaming-auto-sign-in", label: t("Sign in to Windows automatically"),
        detail: autoLogon?.otherUser ? t("Configured for {account}", { account: autoLogon.otherUser }) : undefined,
        value: !!autoLogon?.enabled,
        set: (enabled) => {
          if (savingAutoLogon.current) return;
          if (enabled) setFlow("autoSignIn");
          else void changeAutoLogon(false);
        } },
      { kind: "toggle", id: "gaming-lock-on-exit", label: t("Lock Windows when leaving Gaming Mode"),
        value: !!prefs?.gamingLockOnExit,
        set: (gamingLockOnExit) => set({ gamingLockOnExit }) },
      { kind: "group", label: t("Gaming Mode") },
      { kind: "toggle", id: "gaming-stream-services", label: t("Start installed Sunshine and streaming services"), value: prefs?.gamingStreamServices !== false,
        set: gamingStreamServices => set({ gamingStreamServices }) },
      { kind: "toggle", id: "xbox-game-bar", icon: "xbox", label: t("Open Xbox Game Bar with Home in Xbox games"), value: !!prefs?.xboxGameBar,
        set: xboxGameBar => set({ xboxGameBar }) },
      // The onboarding's Game Bar step, reachable again without redoing the onboarding.
      { kind: "button", id: "windows-game-bar", label: t("Windows Game Bar settings"), description: t("Turn off ‘Allow your controller to open Game Bar’ so the Home button opens Aster’s Control Center."),
        run: () => { void invoke("open_game_bar_settings").catch(() => toast(t("Could not open Game Bar settings. Open Gaming › Game Bar in Windows Settings."), "warn")); } },
      { kind: "toggle", id: "gaming-hide-pointer", label: t("Hide the idle pointer in Gaming Mode"), value: prefs?.gamingCursorAutoHide !== false,
        set: gamingCursorAutoHide => set({ gamingCursorAutoHide }) },
      ...(prefs?.gamingCursorAutoHide === false ? [] : [choice("gaming-pointer-delay", t("Pointer inactivity delay"), prefs?.gamingCursorDelay ?? 250,
        [250, 500, 1000, 2500, 5000].map(ms => [ms, t("{n} ms", { n: ms })] as const), gamingCursorDelay => set({ gamingCursorDelay }))]),
      { kind: "button", id: "gaming-startup-apps", label: t("Processes to start in Gaming Mode"), value: String(prefs?.gamingStartupProcesses?.length ?? 0),
        run: () => setFlow("gamingStartupProcesses") },
    ],
    // Andrea, 23 Dec: a category of its own, under Audio, with the drivers right after the controllers.
    devices: [
      { kind: "group", label: t("Devices") },
      ...(devices.controllers ?? []).map((controller): Row => ({ kind: "button", id: `device-${controller.id}`,
        label: controller.name || t("Controller"), detail: connectionLabel(controller), description: controllerHelp(controller), leading: <ControllerMark controller={controller} />,
        run: () => controllerAction(controller, setUnpairing) })),
      ...(devices.controllers?.length === 0 ? [{ kind: "button", id: "devices-none", label: t("No controller connected"), leading: <span className="devices-mark"><ShortcutGlyph icon={DEVICE_ICONS.gamepad} /></span>, run: () => setFlow("bluetooth") } satisfies Row] : []),
      { kind: "button", id: "devices-connect", label: t("Connect new controller"), leading: <BluetoothMark />, run: () => setFlow("bluetooth") },
      // Andrea, 14 Dec: only while one or more DualSense are connected; on unless turned off.
      ...((devices.controllers ?? []).some((controller) => controller.vendorId === 0x054c && [0x0ce6, 0x0df2, 0x0e5f].includes(controller.productId))
        ? [{ kind: "toggle", id: "pad-haptics", label: t("Haptic feedback when navigating with DualSense"), value: prefs?.padHaptics !== false,
          set: (padHaptics: boolean) => set({ padHaptics }) } satisfies Row] : []),
      // Andrea, 21 Dec: a switch for the combination, and the list of combinations only while it is on.
      { kind: "toggle", id: "home-combo", label: t("Open Home with a button combination"), value: homeShortcutIndex(prefs?.homeShortcut) > 0,
        set: (combo: boolean) => set({ homeShortcut: combo ? 1 : 0 }) },
      ...(homeShortcutIndex(prefs?.homeShortcut) > 0 ? [choice("home-shortcut", t("Button combination"), homeShortcutIndex(prefs?.homeShortcut),
        HOME_BUTTONS.slice(1).map((_, index) => [index + 1, <HomeShortcutGlyph profile={padProfile} index={index + 1} />] as const),
        homeShortcut => set({ homeShortcut }))] : []),
      { kind: "button", id: "pad-shortcuts", label: t("Show controller shortcuts"), run: () => setFlow("padShortcuts") },
      ...(controllerDriverRows.length ? [{ kind: "group" as const, label: t("Controller drivers") }, ...controllerDriverRows] : []),
    ],
    system: [
      { kind: "group", label: t("System") },
      // Andrea, 17 Dec: first in System, before Windows Update.
      { kind: "button", id: "aster-update", label: t("Aster updates"), value: asterRelease ? t("Version {version}", { version: asterRelease.version }) : undefined,
        run: () => setFlow("asterUpdate") },
      ...(isTauri ? [{ kind: "button", id: "windows-update", label: t("Windows Update"), run: () => setFlow("windowsUpdate") } as Row] : []),
      { kind: "button", id: "setup", label: t("Run setup again"), run: openSetup },
      { kind: "button", id: "reset-guides", label: t("Show the guides again"),
        run: () => void patchAster({ completedGuides: [] }).then(() => toast(t("The guides will show again"), "good"))
          .catch((error) => toast(errorText(error), "warn")) },

      ...(updatesHere() ? [{ kind: "button", id: "update", label: update ? t("Update to Aster {version}", { version: update }) : t(checkingUpdate ? "Checking for updates…" : "Check for updates"),
        run: () => void (update ? installUpdate() : checkForUpdateNow()) } as Row] : []),
      ...(wifi || networks.length ? [
        { kind: "group" as const, label: t("Internet connection") },
        ...(wifi ? [{ kind: "toggle", id: "network-wifi-switch", label: "Wi-Fi", value: wifi.on, set: switchWifi } as ActionRow] : []),
        ...(wifi?.on ? [{ kind: "button", id: "network-join", label: t("Connect to a Wi-Fi network"), run: () => setFlow("wifiJoin") } as ActionRow] : []),
        ...networks.map((network): ActionRow => ({ kind: "button", id: networkRowId(network), label: network.name, value: networkState(network),
          run: () => { setChosenNetwork(network); setFlow("network"); } })),
      ] : []),
      ...(powerControls.length ? [
        { kind: "group" as const, label: t("Power and processor") },
        ...powerControls.map((control): ActionRow => {
          const { id, label, description } = control;
          return control.kind === "toggle"
            ? { kind: "toggle", id, label, description, value: control.checked, set: control.run }
            : { kind: "button", id, label, description, run: () => {}, choices: {
              selected: control.value, options: control.options, onOpen: control.onOpen, choose: control.select,
            } };
        }),
      ] : []),
      ...(isTauri ? [
        { kind: "group", label: t("Aster backup") },
        { kind: "button", id: "backup-create", label: t("Create a backup"), run: () => { setBackupAction("create"); setFlow("backup"); } },
        { kind: "button", id: "backup-restore", label: t("Choose a backup"), run: () => { setBackupAction("restore"); setFlow("backup"); } },
      ] as Row[] : []),
      ...(isTauri ? [
        { kind: "group", label: t("Power") },
        ...systemActions.filter(([action]) => action !== "quit" || canQuit)
          .map(([, { id, label }]): Row => ({ kind: "button", id, label: t(label), run: () => updateFlow(id) })),
        { kind: "group", label: t("Need help?") },
        { kind: "button", id: "diagnostics", label: t("Export diagnostics"),
          run: () => { if (!exportingDiagnostics.current) setFlow("diagnostics"); } },
      ] as Row[] : []),
      { kind: "group", label: t("Support and credits") },
      { kind: "button", id: "support-development", label: t("Support Aster’s development"),
        run: () => { void api.openUrl("https://ko-fi.com/lozazamastro").catch(error => toast(errorText(error), "warn")); } },
      { kind: "button", id: "credits", label: t("Credits"), value: `Aster ${version}`, run: () => setFlow("credits") },
    ],
  };
  // Y searches the settings themselves: every row of every category whose name, value or explanation
  // matches, grouped under its category, and usable in place. B clears the search.
  const fold = (text: string) => text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLocaleLowerCase();
  const searchRows: Row[] | null = searchQuery === null ? null : (() => {
    const words = fold(searchQuery).split(/\s+/).filter(Boolean);
    const found: Row[] = [];
    for (const [id, label] of CATEGORIES) {
      const matches = sections[id].filter(isAction).filter((item) => {
        if (item.id.startsWith("theme:") || item.id.startsWith("accent:")) return false;
        const text = fold([item.label, "detail" in item ? item.detail : "", "value" in item && typeof item.value === "string" ? item.value : "",
          ("description" in item && item.description) || settingHelpText(item.id), t(label)].filter(Boolean).join(" "));
        return words.every((word) => text.includes(word));
      });
      if (matches.length) found.push({ kind: "group", label: t(label) }, ...matches);
    }
    return found;
  })();
  const accountsPage = category === "accounts" && searchQuery === null;
  const leaveAccounts = () => {
    setCategory("library");
    setRowId("category-accounts");
    setZone("rows");
  };
  const rows = searchRows ?? sections[category];
  const actions = rows.filter(isAction);
  // The two startup modes cannot hold the focus while Aster does not open with the PC: their switch takes it.
  const isMode = (item: ActionRow | undefined) => item?.kind === "button" && !!item.mode;
  const effectiveRow = category === "appearance"
    ? rowId === "accent" ? accentSelected : rowId === "theme" ? themeSelected : rowId
    : startup === "off" && rowId?.startsWith("mode-") ? "startup-open" : rowId;
  const row = Math.max(0, actions.findIndex((item) => item.id === effectiveRow));
  const selected = actions[row];
  const slider = selected?.kind === "slider" && selected.id === editingVolume && zone === "rows" ? selected : undefined;
  const activeChoices = actions.find((item): item is Extract<ActionRow, { kind: "button" }> => item.kind === "button" && item.id === openChoice)?.choices;
  const section = CATEGORIES.find(([id]) => id === category)!;
  // The subtitle preview follows the value under the cursor while a subtitle choice is open.
  const previewKey = openChoice ? CAPTION_PREVIEW[openChoice] : undefined;
  const previewCaptions = previewKey ? cinemaCaptions({ ...captions, [previewKey]: previewKey === "size" ? Number(choiceFocus) : choiceFocus }) : captions;
  const contextItem = zone === "categories" ? { id: "category-" + category, label: t(section[1]) } : selected;
  const dismissChoices = () => {
    if (openChoice) list.current?.querySelector<HTMLButtonElement>(`[data-preference-picker="${openChoice}"] .setup-news-select`)?.focus({ preventScroll: true });
    setOpenChoice(null);
  };
  const selectChoice = (id: string) => { activeChoices?.choose(id); dismissChoices(); };
  const chooseCategory = (next: Category) => {
    if (next !== category) setRowId(null);
    setCategory(next);
    setZone("categories");
  };
  const activate = (item: ActionRow | undefined) => {
    if (!item) return;
    if (item.kind === "toggle") {
      const control = list.current?.querySelector(`[data-setting="${CSS.escape(item.id)}"]`) ?? null;
      const feedback = prepareControlFeedback(control, "a");
      item.set(!item.value);
      feedback?.();
    }
    else if (item.kind === "slider") {
      setRowId(item.id);
      setEditingVolume((previous) => previous === item.id ? null : item.id);
      sound.select();
    }
    else if (item.choices) {
      if (openChoice === item.id) dismissChoices();
      else if (item.choices.options.length) { item.choices.onOpen?.(); setOpenChoice(item.id); setChoiceFocus(item.choices.selected); }
    }
    else { item.run(); sound.select(); }
  };
  // Andrea, 14 Dec: «il colore di accento dovrebbe cambiare anche se faccio l'over sul colore d'accento. Senza
  // selezionarlo attivamente»: the DualSense light shows the swatch under the focus; leaving it brings back
  // the colour in use. The automatic swatch has no colour of its own.
  const accentInFocus = zone === "rows" && rowId?.startsWith("accent:#") ? rowId.slice("accent:".length) : null;
  useEffect(() => {
    previewPadLight(accentInFocus);
    return () => previewPadLight(null);
  }, [accentInFocus]);
  const bindAppearance = (id: string) => ({
    className: zone === "rows" && selected?.id === id ? "is-focused" : "",
    onFocus: () => { setRowId(id); setZone("rows"); },
    onClick: () => { setRowId(id); setZone("rows"); activate(actions.find((item) => item.id === id)); },
  });
  const selectFolder = (path: string | null) => {
    setFlow(null);
    if (!path) return;
    const current = musicFolders(useStore.getState().settings?.aster);
    const canonical = (value: string) => value.replace(/[/\\]+/g, "/").replace(/\/$/, "").toLowerCase();
    const existing = current.find((item) => canonical(path) === canonical(item.path));
    if (existing) { set({ musicFolder: existing.path }); return; }
    const name = path.split(/[/\\]/).filter(Boolean).at(-1) ?? t("Music folder");
    set({ musicFolder: path, musicFolders: [...current, { path, name, id: crypto.randomUUID() }] });
    // A folder just added is scanned now: music is no longer looked for at every start.
    // Andrea, 22 Dec: on the whole screen, with Aster among the discs and the bar, as in setup.
    setMusicImport(path);
    setFlow("musicImport");
  };

  return <SettingsInput active={active && !flow && !openChoice && !searchPrompt} zone={zone}
    onCategory={(direction) => {
      if (searchQuery !== null) { setSearchQuery(null); setRowId(null); }
      const current = SHOWN_CATEGORIES.findIndex(([id]) => id === (category === "accounts" ? "library" : category));
      const next = SHOWN_CATEGORIES[current + direction];
      if (!next) return "edge";
      chooseCategory(next[0]);
    }}
    onRow={(direction, horizontal) => {
      if (category === "appearance" && !searchRows && selected) {
        const onTheme = selected.id.startsWith("theme:");
        const onAccent = selected.id.startsWith("accent:");
        if (horizontal && (onTheme || onAccent)) {
          const next = actions[row + direction];
          if (next?.id.split(":")[0] === selected.id.split(":")[0]) return setRowId(next.id);
          return direction < 0 ? setZone("categories") : "edge";
        }
        if (!horizontal && onTheme && direction > 0) return setRowId(accentSelected);
        if (!horizontal && onTheme && direction < 0) return setRowId("keyboard-layout");
        if (!horizontal && selected.id === "keyboard-layout" && direction > 0) return setRowId(themeSelected);
        if (!horizontal && onAccent) return setRowId(direction < 0 ? themeSelected : "tabs");
        if (!horizontal && selected.id === "tabs" && direction < 0) return setRowId(accentSelected);
      }
      const activeMode = selected?.kind === "button" ? selected.mode : undefined;
      if (horizontal) {
        if (category === "accounts" && direction < 0) {
          if (searchQuery !== null) return setSearchQuery(null);
          return leaveAccounts();
        }
        if (direction < 0 && activeMode !== "gaming") return setZone("categories");
        if (direction < 0) return setRowId("mode-desktop");
        return activeMode === "desktop" ? setRowId("mode-gaming") : "edge";
      }
      const offset = activeMode && (direction < 0 ? activeMode === "gaming" : activeMode === "desktop") ? 2 * direction : direction;
      let target = row + offset;
      while (startup === "off" && isMode(actions[target])) target += direction;
      const next = actions[target];
      if (!next) return "edge";
      setRowId(next.id);
    }}
    onEnter={() => setZone("rows")} onActivate={() => activate(selected)}
    onLeave={() => {
      if (accountsPage) return leaveAccounts();
      if (searchQuery !== null) {
        setSearchQuery(null);
        setRowId(null);
        if (category === "accounts") return;
      }
      setZone("categories");
    }}
    onBack={() => { if (searchQuery !== null) { setSearchQuery(null); setRowId(null); return true; } return returnFromSettings(); }}
    onSearch={() => setSearchPrompt(true)} searching={searchQuery !== null}
    onPreview={zone === "rows" && searchQuery === null && selected?.id === "ambient"
      ? () => previewScreensaver(() => setPreviewFocusPending(true)) : undefined}>
    <SettingsVolumeInput slider={active ? slider : undefined} onClose={() => setEditingVolume(null)} />
    <SettingsChoiceInput active={active && !!activeChoices} choices={activeChoices?.options ?? []}
      focus={choiceFocus} onFocus={setChoiceFocus} onSelect={selectChoice} onClose={dismissChoices} />
    {active && !guide.complete && !flow && !accountsPage && <FirstVisitGuide steps={SETTINGS_GUIDE} index={guide.index}
      onAdvance={() => {
        if (guide.index === SETTINGS_GUIDE.length - 1) return guide.finish();
        guide.setIndex(guide.index + 1);
        setCategory(SETTINGS_GUIDE[guide.index + 1].category);
      }}
      onBack={() => {
        if (guide.index === 0) return guide.finish();
        guide.setIndex(guide.index - 1);
        setCategory(SETTINGS_GUIDE[guide.index - 1].category);
      }} />}
    <main className="settings aster-settings" data-automatic-accent={(prefs?.accent ?? DEFAULT_ACCENT) === ""} aria-labelledby="aster-settings-title">
      <h1 className="page-title" id="aster-settings-title">{t(accountsPage ? "Accounts" : "Settings")}</h1>
      {searchPrompt && <TextPrompt title={t("Search settings")} hint={t("Settings")} initial={searchQuery ?? ""} maxLength={60}
        onDone={(value) => {
          setSearchPrompt(false);
          const query = value?.trim();
          if (!query || query === searchQuery) return;
          setSearchQuery(query);
          setRowId(null);
          setZone("rows");
        }} />}
      <div className="settings-body" inert={!!flow}>
        {!accountsPage && <nav className="aster-settings-nav" aria-labelledby="aster-settings-title">
          <SetupScroll frameClassName="is-panel-list" className="aster-settings-categories raised-key-scope" label={t("Settings")} viewportRef={categoryList}>
            {SHOWN_CATEGORIES.map(([id, label, icon]) => <button key={id} type="button" data-guide-target={"settings-" + id} className={`settings-cat raised-key${id === category ? " is-current" : ""}${id === category && zone === "categories" ? " is-focused" : ""}`}
              aria-current={id === category ? "true" : undefined} aria-controls="aster-settings-options"
              onFocus={() => chooseCategory(id)} onClick={() => chooseCategory(id)}>
              <span className="settings-cat-icon raised-key-icon" aria-hidden="true">{hasSettingsShortcut("category-" + id) ? <SettingsShortcutIcon id={"category-" + id} /> : <SettingsCategoryIcon name={icon} />}</span>
              <span data-guide-label="">{t(label)}</span>
              {id === "system" && update && <span className="settings-badge" role="img" aria-label={t("Update to Aster {version}", { version: update })} />}
            </button>)}
          </SetupScroll>
        </nav>}
        <SetupScroll frameClassName="is-panel-list aster-settings-panel" className="aster-settings-list" label={t(section[1])} viewportRef={list}>
          <div ref={categoryPanel} id="aster-settings-options" className="aster-settings-rows" data-settings-category={searchQuery !== null ? "search" : category}>
            {searchQuery !== null && <p className="aster-settings-search-title" role="status">
              {t(actions.length ? "Results for «{query}»" : "No settings match «{query}»", { query: searchQuery })}</p>}
            {rows.map((item, index) => {
              if (item.kind === "group") return <h2 className="aster-settings-group" key={`group-${index}`}>{item.label}</h2>;
              if (item.kind === "slider") {
                const selectedVolume = zone === "rows" && selected?.id === item.id;
                const editing = editingVolume === item.id;
                const valueLabel = item.scale?.text(item.value) ?? `${item.value}%`;
                return <div key={item.id} className={`setting aster-settings-volume${selectedVolume && !editing ? " is-focused" : ""}`} data-ranged={!!item.scale || undefined}
                  onBlur={(event) => { if (!event.currentTarget.contains(event.relatedTarget)) setEditingVolume((previous) => previous === item.id ? null : previous); }}>
                  <button type="button" data-setting={item.id} className="aster-settings-copy" aria-pressed={editing}
                    onFocus={() => { setRowId(item.id); setZone("rows"); }}
                    onClick={() => { setRowId(item.id); setZone("rows"); activate(item); }}>
                    <SettingsShortcutIcon id={item.id} /><strong>{item.label}</strong>
                  </button>
                  <VolumeSlider label={item.label} value={item.value} max={item.scale?.max} step={item.scale?.step}
                    directFocused={active && selectedVolume && !flow && !route && !openChoice && !searchPrompt && !signInAsk
                      && !display.pending && !previewFocusPending && (guide.complete || accountsPage)}
                    aria-valuetext={item.scale ? valueLabel : undefined} focused={editing} onChange={item.set}
                    onFocus={() => { setRowId(item.id); setZone("rows"); setEditingVolume(item.id); }} />
                  <output>{valueLabel}</output>
                </div>;
              }
              if (item.kind === "button" && item.choices) return <PreferenceDropdown key={item.id} id={item.id}
                leading={<SettingsShortcutIcon id={item.id} />} label={item.label} options={item.choices.options} selected={item.choices.selected}
                open={openChoice === item.id} optionFocus={choiceFocus} focused={zone === "rows" && selected?.id === item.id}
                onFocus={() => { setRowId(item.id); setZone("rows"); }} onOpen={() => activate(item)}
                onFocusOption={setChoiceFocus} onSelect={selectChoice} onDismiss={() => setOpenChoice(null)} />;
              if (item.id.startsWith("theme:") || item.id.startsWith("accent:")) {
                return item.id !== themeChoice(appearanceThemes[0][0]) ? null : <div className="aster-settings-appearance" key="appearance">
                  <ThemeCards value={prefs?.theme ?? "dark"} bind={bindAppearance} />
                  <AccentSwatches value={prefs?.accent ?? DEFAULT_ACCENT} bind={bindAppearance} />
                </div>;
              }
              if (item.kind === "button" && item.mode) {
                if (item.mode === "gaming") return null;
                return <div className="aster-settings-mode-grid" role="radiogroup" aria-label={t("Mode at Windows sign-in")}
                  aria-busy={startupMode.reading || undefined} key="modes">
                  {MODES.map(([mode, label, detail]) => {
                    const id = `mode-${mode}`;
                    const checked = startup === mode;
                    return <button key={mode} type="button" role="radio" aria-checked={checked} disabled={startup === "off"}
                      className={`aster-row aster-mode-choice${zone === "rows" && selected?.id === id ? " is-focused" : ""}`}
                      data-setting={id} onFocus={() => { setRowId(id); setZone("rows"); }}
                      onClick={() => { setRowId(id); setZone("rows"); activate(actions.find((candidate) => candidate.id === id)); }}>
                      <StartupModeIcon gaming={mode === "gaming"} />
                      <svg className="aster-mode-check" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                        <path d="m4 10 4 4 8-8" />
                      </svg>
                      <strong>{t(label)}</strong><small>{t(detail)}</small>
                    </button>;
                  })}
                  {startupMode.failed && <small role="status" style={{ gridColumn: "1 / -1" }}>
                    {t("Could not read the mode configured for Windows sign-in")}
                  </small>}
                </div>;
            }
            return <button className={`setting${zone === "rows" && selected?.id === item.id ? " is-focused" : ""}`} type="button" key={item.id}
              data-setting={item.id} data-guide-target={item.id === "category-accounts" ? "settings-accounts" : undefined}
              role={item.kind === "toggle" ? "switch" : undefined} aria-checked={item.kind === "toggle" ? item.value : undefined}
              aria-label={item.kind === "toggle" && item.markOnly ? item.label : undefined}
              onFocus={() => { setRowId(item.id); setZone("rows"); }} onClick={() => { setRowId(item.id); setZone("rows"); activate(item); }}>
              <span className="aster-settings-copy">
                {rowMark(item) ?? <SettingsShortcutIcon id={item.id} />}
                {!(item.kind === "toggle" && item.markOnly) && <span><strong data-guide-label={item.id === "category-accounts" ? "" : undefined}>{item.label}</strong>{item.detail && <small>{item.detail}</small>}</span>}
              </span>
              {item.kind === "toggle" ? <span aria-hidden="true" className={`switch${item.value ? " on" : ""}`}><span /></span>
                : item.value && <span className="aster-row-value">{item.value}</span>}
            </button>;
          })}
          </div>
        </SetupScroll>
        {contextItem && <SettingsContext item={contextItem} categories={accountsPage ? list : categoryList} square={prefs?.gameCoverShape === "square"}
          illustration={"kind" in contextItem && !(contextItem.kind === "toggle" && contextItem.markOnly) ? rowMark(contextItem) : zone === "categories" && !hasSettingsShortcut(contextItem.id) ? <SettingsCategoryIcon name={section[2]} /> : undefined}
          choice={activeChoices?.options.find(option => option.id === choiceFocus)?.label}
          showCounts={prefs?.showCollectionCounts !== false}
          after={contextItem.id in CAPTION_PREVIEW ? <StremioCaptionPreview prefs={previewCaptions} />
            // The pad's mouse and keyboard shortcut in the marks of the pad in hand: Home + Start, or the combination + RT.
            : contextItem.id === "home-combo" || contextItem.id === "home-shortcut"
              ? <p className="aster-settings-context-choice">{t("Mouse and keyboard on or off")}{" "}
                <PadControlShortcutGlyph profile={padProfile} index={homeShortcutIndex(prefs?.homeShortcut)} /></p>
            : undefined} />}
      </div>
      <AnimatePresence onExitComplete={() => requestAnimationFrame(() => {
        const row = list.current?.querySelector<HTMLButtonElement>("button.setting.is-focused");
        if (row?.closest(".view.is-active") && !document.querySelector("dialog:modal")) row.focus({ preventScroll: true });
      })}>{keepPopup && pendingPower && <ShellPowerConfirmation key={pendingPower} action={pendingPower} priority={Layer.modal + 1}
        close={() => updateFlow(null)} />}</AnimatePresence>
      <AnimatePresence>{keepPopup && flow === "installedGames" && <InstalledGamesDialog key="installed-games" onClose={closeFlow} />}</AnimatePresence>
      <AnimatePresence>{flow === "addGameFolder" && <SettingsGameFolderImport key={flow} onClose={closeFlow} onImported={gameFolders.replace} />}</AnimatePresence>
      {flow === "linkedFolders" && <LinkedGameFolders folder={gameFolders.folders?.find((folder) => folder.id === gameFolderId)} replace={gameFolders.replace} onClose={closeFlow} />}
      {flow === "gamingStartupProcesses" && <GamingStartupProcesses onClose={closeFlow} />}
      {activeView === "settings" && flow === "windowsUpdate" && <WindowsUpdate onClose={closeFlow} />}
      {activeView === "settings" && flow === "asterUpdate" && <AsterUpdates onClose={closeFlow} />}
      <AnimatePresence>{keepPopup && flow === "bluetooth" && <BluetoothPairing key="bluetooth" onClose={closeFlow} onPaired={devices.refresh} />}</AnimatePresence>
      <AnimatePresence>{keepPopup && flow === "wifiJoin" && <WifiJoin key="wifi-join" onClose={closeFlow} onJoined={internet.refresh} />}</AnimatePresence>
      {activeView === "settings" && flow === "network" && openNetwork && <NetworkSettings key={openNetwork.id} network={openNetwork} wifiOff={wifi?.on === false} refresh={internet.refresh} onClose={closeFlow} />}
      <AnimatePresence>{keepPopup && flow === "padShortcuts" && <PadShortcutsSheet key="pad-shortcuts" close={closeFlow} />}</AnimatePresence>
      <AnimatePresence>{keepPopup && unpairing && <UnpairConfirmation key={unpairing.id} controller={unpairing}
        close={() => setUnpairing(null)} done={() => { setUnpairing(null); devices.refresh(); }} />}</AnimatePresence>
      {flow === "hiddenGames" && <PanelList title={t("Hidden games")} onClose={closeFlow} themedScroll
        context={item => <SettingsContext item={{ id: "hidden-game", label: item.label }} />}
        rows={hidden.map((game) => ({
          id: game.id, label: game.name, value: <PanelRowAction label={t("Unhide")} />, run: () => void setHidden(game, false),
        }))}>
        {hidden.length === 0 && <p className="aster-panel-heading" role="status">{t("No hidden games")}</p>}
      </PanelList>}
      {flow === "refreshMusic" && <MusicLibraryRefresh id="refreshMusic" onClose={closeFlow} />}
      {flow === "musicImport" && musicImport && <MusicFolderImport key={musicImport} path={musicImport}
        onClose={closeFlow} />}
      {flow === "retroAchievements" && <AchievementSettings provider="retro" onClose={closeFlow} />}
      {flow === "rpcs3Trophies" && <AchievementSettings provider="rpcs3" onClose={closeFlow} />}
      {flow === "artworkSources" && <ArtworkSourcesSettings onClose={closeFlow} />}
      {flow === "iidbKey" && <ArtworkSourcesSettings provider="iidb" onClose={closeFlow} />}
      {flow === "newsCountry" && <NewsPreferences page="country" fixedSection onClose={closeFlow} />}
      {flow === "newsTopics" && <NewsPreferences page="topics" fixedSection onClose={closeFlow} />}
      {flow === "newsFeeds" && <NewsPreferences page="feeds" fixedSection onClose={closeFlow} />}
      {flow === "gameThemesStream" && <GameThemeBatch key={flow} delivery="stream" ask={!!batchScope} origin={batchScope?.origin} onClose={closeFlow} />}
      {flow === "gameThemesDownload" && <GameThemeBatch key={flow} delivery="download" ask={!!batchScope} origin={batchScope?.origin} onClose={closeFlow} />}
      {flow === "gameSoundbitesDownload" && <GameThemeBatch key={flow} delivery="soundbite" ask={!!batchScope} origin={batchScope?.origin} onClose={closeFlow} />}
      {flow === "gameThemesDelete" && <GameThemeDownloadConfirmation onClose={closeFlow} />}
      {flow === "gameSoundbitesDelete" && <GameSoundbiteDeleteConfirmation onClose={closeFlow} />}
      {flow === "ytdlpUpdate" && <AccountCard key={flow} role="alertdialog" title={t("Update yt-dlp?")}
        intro={t("Update only if streaming or downloading game themes keeps failing. Aster installs the yt-dlp version verified for this release.")}
        onClose={closeFlow} backLabel="No" actions={[
          { id: "no", icon: "back", label: t("No"), run: closeFlow },
          { id: "yes", icon: "sync", label: t("Update yt-dlp"), run: () => { closeFlow(); void youtubeTool.update(); } },
        ]} />}
      {flow === "gameThemesUnlink" && <StreamingThemesClearConfirmation onClose={closeFlow} />}
      {(flow === "coverVertical" || flow === "coverSquare" || flow === "missingLogos" || flow === "missingBackgrounds")
        && <CoverBatch variant={flow === "coverVertical" ? "vertical" : flow === "coverSquare" ? "square" :
          flow === "missingLogos" ? "logo" : "hero"} onClose={closeFlow} />}
      {flow === "curtainBackgrounds" && <CoverBatch key={flow} variant="curtain" ask={!!batchScope} origin={batchScope?.origin} onClose={closeFlow} />}
      {flow === "manageMusicFolder" && <AccountCard key={flow} service={t("Local music")}
        artwork={<AsterIcon name="folderMusic" />} title={managedFolder?.name || t("Music folder")}
        intro={managedFolder?.path} onClose={closeFlow} actions={[
          { id: "select", icon: "signin", label: t("Select"), run: () => {
            if (managedFolder) set({ musicFolder: managedFolder.path });
            closeFlow();
          } },
          { id: "remove", icon: "trash", label: t("Remove from music library"), run: () => setFlow("removeMusic") },
        ]} />}
      <AnimatePresence>{flow === "manageEmulator" && managedEmulator && <AccountCard key={flow} service={t("Emulators and ROMs")}
        artwork={<EmulatorMark preset={managedEmulator.preset ?? ""} />} title={managedEmulator.name}
        intro={managedEmulator.executable} introScroll onClose={closeFlow} actions={[
          ...(isTauri ? [
            { id: "open", icon: "play", label: t("Open emulator"), run: () => {
              void openEmulatorSetup(managedEmulator.executable)
                .catch((error) => toast(errorText(error), "warn"));
            } },
            { id: "folder", icon: "folder", label: t("Open emulator folder"), run: () => {
              void openEmulatorFolder(managedEmulator.executable).catch((error) => toast(errorText(error), "warn"));
            } },
          ] satisfies AccountAction[] : []),
          // Andrea, 10 Dec (E83): the update check lives in this pop-up.
          ...(isTauri && managedEmulator.preset && managedEmulator.preset !== "custom" ? [(() => {
            const found = emulatorUpdate?.id === managedEmulator.id ? emulatorUpdate.result : undefined;
            const preset = managedEmulator.preset!;
            const check = (apply: boolean) => {
              setEmulatorUpdate({ id: managedEmulator.id, result: found, working: true });
              const version = found?.method === "melondsds" ? found.latestVersion : undefined;
              void (apply ? updateEmulator(preset, managedEmulator.executable || undefined, version)
                : checkEmulatorUpdate(preset, managedEmulator.executable || undefined)).then((result) => {
                setEmulatorUpdate({ id: managedEmulator.id, result });
                // The notice carries the emulator's own logo, as its row in the activity menu does.
                notify(result.method === "melondsds"
                  ? `melonDS DS · ${t(result.status === "updated" ? "Up to date" : emulatorMaintenanceLabels[result.status])}`
                  : t(emulatorMaintenanceLabels[result.status]), "info", "system", false, { icon: emulatorMarkSource(activityEmulator(preset)) });
              }, (error) => { setEmulatorUpdate({ id: managedEmulator.id, result: found }); toast(errorText(error), "warn"); });
            };
            if (found?.method === "melondsds" && found.status === "updateAvailable" && managedEmulator.executable) {
              return { id: "update", icon: "sync", label: `${t("Update")} melonDS DS`, pending: !!emulatorUpdate?.working,
                run: () => { if (!emulatorUpdate?.working) setCoreRequest({ id: managedEmulator.id,
                  executable: managedEmulator.executable, apply: () => check(true) }); } };
            }
            return found?.method === "winget" && found.status === "updateAvailable"
              ? { id: "update", icon: "sync", label: t("Update emulator"), run: () => check(true) }
              : found?.method === "official" && found.officialUrl && ["manualUpdate", "updateAvailable", "versionUnknown"].includes(found.status)
                ? { id: "update", icon: "sync", label: t("Official update page"), run: () => void api.openUrl(found.officialUrl!).catch((error) => toast(errorText(error), "warn")) }
                : { id: "update", icon: "sync", label: t("Check for emulator updates"), run: () => { if (!emulatorUpdate?.working) check(false); } };
          })() satisfies AccountAction] : []),
          { id: "settings", icon: "adjustments", label: t("Emulator settings"), run: () => { setGraphicsFromCard(true); openEmulationGraphics(managedEmulator.id); } },

        ]} />}</AnimatePresence>
      {flow === "manageEmulator" && coreRequest && managedEmulator?.id === coreRequest.id
        && managedEmulator.executable === coreRequest.executable && emulatorUpdate?.result &&
        <CoreUpdateConfirmation update={emulatorUpdate.result} close={() => setCoreRequest(undefined)}
          confirm={() => { setCoreRequest(undefined); coreRequest.apply(); }} />}
      {flow === "removeMusic" && <AccountCard key={flow} role="alertdialog" service={managedFolder?.name}
        title={t("Remove music folder")} intro={t("Your files stay on this PC.")} onClose={closeFlow} actions={[
          { id: "keep", icon: "back", label: t("Keep folder"), run: closeFlow },
          { id: "remove", icon: "trash", label: t("Remove from music library"), run: () => {
            const remaining = folders.filter(folder => folder.id !== selectedMusicFolder);
            set({ musicFolders: remaining, musicFolder: prefs?.musicFolder === managedFolder?.path ? remaining[0]?.path : prefs?.musicFolder });
            closeFlow();
          } },
        ]} />}
      {flow === "musicFolder" && <FolderPicker cancelDirect initial={prefs?.musicFolder ?? null} onDone={selectFolder} title={t("Choose music folder")} />}
      {flow === "cinemaFolder" && <FolderPicker initial={prefs?.cinemaDownloadFolder ?? null} title={cinemaText("Download folder")}
        onDone={(folder) => {
          closeFlow();
          if (!folder || folder === prefs?.cinemaDownloadFolder) return;
          void relocateCinemaDownloads(folder).then((destination) => {
            useStore.setState((state) => state.settings ? {
              settings: { ...state.settings, aster: { ...state.settings.aster, cinemaDownloadFolder: destination } },
            } : state);
          }).catch((error) => toast(cinemaText(String(error) === "cinema-relocation-busy"
            ? "Pause the active download before changing the folder" : "Could not move downloads"), "warn"));
        }} />}
      {flow === "weather" && <section className="aster-modal aster-settings-weather" aria-modal="true" role="dialog" aria-label={t("Weather")}>
        <SetupWeather controlCenter priority={Layer.modal + 1} onBack={closeFlow} onNext={closeFlow} />
      </section>}
      {flow === "startupMode" && <AccountCard role="alertdialog" title={t("Change the default startup mode?")}
        service={t(startupChoice[1])} intro={t(startupChoice[2])} onClose={closeFlow} backLabel="Cancel"
        actions={[
          { id: "cancel", icon: "back", label: t("Cancel"), run: closeFlow },
          { id: "confirm", icon: "check", label: t("Confirm"), run: () => {
            closeFlow();
            void setStartup(startupChoice[0]);
          } },
        ]} />}
      {flow === "autoSignIn" && <AccountCard role="alertdialog" title={t("Sign in to Windows automatically?")}
        service={autoLogon?.account || t("Windows sign-in")}
        intro={autoLogon?.otherUser
          ? t("Automatic sign-in is currently set for {other}. Continuing replaces it with {account}, verifies this account’s password in Windows’ own prompt (stored encrypted in LSA Secrets), and locks Windows whenever you leave Gaming Mode.",
            { other: autoLogon.otherUser, account: autoLogon.account || t("Windows sign-in") })
          : t("Windows will ask for administrator permission and then open its own sign-in prompt to verify this account’s password. The password is stored encrypted by Windows in LSA Secrets, and Aster will lock Windows whenever you leave Gaming Mode.")}
        onClose={closeFlow} backLabel="Cancel"
        actions={[
          { id: "cancel", icon: "back", label: t("Cancel"), run: closeFlow },
          { id: "confirm", icon: "check", label: t("Continue"), run: () => {
            closeFlow();
            void changeAutoLogon(true);
          } },
        ]} />}
      {keepPopup && flow === "interfaceTrack" && <InterfaceMusicTrackPicker onClose={closeFlow}
        onSelect={(track) => persistInterfaceMusic({ track, start: 0 })} />}
      <AnimatePresence>{flow === "tabs" && <TabManager key="tabs" onClose={closeFlow} />}</AnimatePresence>
      <AnimatePresence>{flow === "cinemaSections" && <CinemaSectionManager key="cinemaSections" onClose={closeFlow} />}</AnimatePresence>
      {(flow === "spotify" || flow === "youtubeMusic") && <MusicAccount key={flow} provider={flow} onClose={closeFlow} />}
      {(flow === "spotifyLibrary" || flow === "spotifyPlayback") && <SpotifyProfileAccount
        playback={flow === "spotifyPlayback"} onClose={closeFlow} onLinked={closeFlow} onUnlinked={closeFlow} />}
      {flow === "discord" && <DiscordAccount active={active} onClose={closeFlow} />}
      {flow === "credits" && <AsterCredits version={version} onClose={closeFlow} />}
      {flow === "backup" && <AsterBackupPanel initialAction={backupAction} onClose={closeFlow} />}
      {flow === "diagnostics" && <FolderPicker cancelDirect title={t("Choose diagnostic report folder")} onDone={saveDiagnostics} />}
      {flow === "speakerLevels" && <SpeakerLevelsPanel onClose={closeFlow} />}
      {flow === "musicEqualizer" && <MusicEqualizerPanel onClose={closeFlow} />}
      {flow === "speakers" && <section className="aster-modal" role="dialog" aria-modal="true" aria-label={t("Test speakers")}>
        <SpeakerTestPanel back={closeFlow} />
      </section>}
      <DisplayModeConfirmation controls={display} />
      {flow === "add" && <AddGame onClose={closeFlow} />}
      <AnimatePresence>{flow === "emulators" && <EmulatorProfiles key="emulators" entry={emulatorEntry} onClose={closeFlow} onGraphics={openEmulationGraphics} />}</AnimatePresence>
      <AnimatePresence>{keepPopup && flow === "texturesDownload" && <EmulationTexturesDownload key="textures-download" origin={batchScope?.origin} onClose={closeFlow} />}</AnimatePresence>
      <AnimatePresence>{keepPopup && flow === "emulationTextures" && <EmulationTextureManager key="textures" onClose={closeFlow} />}</AnimatePresence>
      <AnimatePresence>{flow === "emulationFolders" && <EmulationFoldersSettings key="emulation-folders" onClose={closeFlow}
        onSearch={(folder) => { setEmulationSearchFolder(folder); setFlow("emulationFolderSearch"); }} />}</AnimatePresence>
      <AnimatePresence>{(flow === "emulationLibrarySetup" || flow === "emulationFolderSearch" || flow === "emulationAddPlatform" || flow === "emulationOffer") && activeView === "settings" &&
        <EmulationLibrarySetup key={flow} entry={flow === "emulationOffer" ? "offer" : flow === "emulationAddPlatform" ? "platform" : flow === "emulationFolderSearch" ? "search" : hasEmulationLibrary ? "addConsoles" : "library"}
          searchFolder={flow === "emulationFolderSearch" ? emulationSearchFolder : undefined}
          onBack={flow === "emulationFolderSearch" ? () => setFlow("emulationFolders") : undefined}
          onClose={() => { if (flow === "emulationOffer") useStore.setState({ consoleOffer: undefined }); closeFlow(); }} />}</AnimatePresence>
      <AnimatePresence>{keepPopup && flow === "disableAudioControl" && <ActionConfirmation key="disableAudioControl"
        title={t("Turn off Aster audio control?")}
        description={t("Games can take exclusive control of the audio output. Aster's music, notifications and Control Center sounds may be silent while you play. You can turn audio control back on here.")}
        confirmLabel={t("Turn off")} priority={Layer.modal + 1} showCancel close={closeFlow}
        confirm={() => { closeFlow(); void changeAudioControl(false); }} />}</AnimatePresence>
      <AnimatePresence>{keepPopup && flow === "emulationLibraryRemove" && <ActionConfirmation
        title={t("Remove emulation library?")} description={t("Aster removes the games from its library and deletes the artwork, themes and soundbites saved only for those games. ROMs, saves and emulator settings stay on your PC. Texture Packs are not deleted: you can remove them from Manage Texture Packs.")}
        confirmLabel={t("Remove")} icon="trash" priority={Layer.modal + 1} showCancel danger close={closeFlow}
        confirm={() => { closeFlow(); void removeEmulatedLibrary(); }} />}</AnimatePresence>
      <AnimatePresence>{keepPopup && flow === "emulationGraphics" && (graphicsProfile
        ? <EmulatorNativeSettings key={graphicsProfile} id={graphicsProfile} onClose={() => { if (graphicsFromCard) { setGraphicsFromCard(false); updateFlow("manageEmulator"); } else updateFlow("emulators"); }} />
        : <EmulationGraphicsSettings withoutAudio configure={() => openEmulator("presets")} onClose={closeFlow} />)}</AnimatePresence>
      <AnimatePresence>{(flow === "steam" || flow === "xbox") && <AccountFlow key={flow} copy={(flow === "steam" ? steamCopy : xboxCopy)(accounts)}
        onChange={(next) => { useStore.setState({ accounts: next }); if (next.xboxGamertag) void checkGamePass(true); }} onClose={closeFlow} />}</AnimatePresence>
      {isExternal(flow) && <ExternalStoreLink key={flow} provider={flow} initialStatus={external[flow]}
        onStatus={(status) => setExternal((current) => ({ ...current, [flow]: status }))} onClose={closeFlow} />}
      {flow === "stremio" && <StremioLink onClose={closeFlow} initialLinked={linked} onLinked={() => setLinked(true)}
        onDisconnected={() => setLinked(false)} />}
    </main>
  </SettingsInput>;
}

function SettingsVolumeInput({ slider, onClose }: {
  slider?: Extract<ActionRow, { kind: "slider" }>;
  onClose: () => void;
}) {
  useInput((action) => {
    if (action === "a" || action === "b") return onClose();
    if (slider && (action === "left" || action === "right" || action === "lb" || action === "rb")) {
      const direction = action === "left" ? -1 : 1;
      const max = slider.scale?.max ?? 100;
      const step = slider.scale?.step ?? 1;
      const jump = sliderJump(action, slider.value, 0, max, step);
      const next = jump ?? Math.max(0, Math.min(max, slider.value + direction * step));
      if (next !== slider.value) {
        sliderSound(slider.value, next, max);
        if (jump === undefined && slider.adjust) slider.adjust(direction);
        else slider.set(next);
      }
      return "silent";
    }
    if (action === "up" || action === "down" || action === "lt" || action === "rt") onClose();
    return false;
  }, Layer.view + 2, !!slider);
  useHints([["dpadx", "Adjust"], ["a", "Done"], ["b", "Done"]], Layer.view + 2, !!slider);
  return null;
}

function SettingsChoiceInput({ active, choices, focus, onFocus, onSelect, onClose }: {
  active: boolean; choices: PreferenceOption[]; focus: string; onFocus: (id: string) => void;
  onSelect: (id: string) => void; onClose: () => void;
}) {
  useInput((action) => {
    if (action === "b") { onClose(); return "silent"; }
    if (action === "a") {
      if (!choices.some(({ id, disabled }) => id === focus && !disabled)) return "edge";
      onSelect(focus);
      return "silent";
    }
    if (action === "up" || action === "down") {
      const index = choices.findIndex(({ id }) => id === focus);
      const next = choices[index + (action === "up" ? -1 : 1)];
      return next ? onFocus(next.id) : "edge";
    }
    return "silent";
  }, Layer.view + 1, active);
  const unavailable = choices.find(({ id }) => id === focus)?.disabled;
  useHints(unavailable ? [["b", "Cancel"]] : [["a", "Select"], ["b", "Cancel"]], Layer.view + 1, active);
  return null;
}

function SettingsInput({ active, zone, onCategory, onRow, onEnter, onLeave, onBack, onActivate, onSearch, searching, onPreview, children }: {
  active: boolean;
  zone: Zone;
  onCategory: (direction: -1 | 1) => "edge" | void;
  onRow: (direction: -1 | 1, horizontal?: boolean) => "edge" | void;
  onEnter: () => void;
  onLeave: () => void;
  onBack: () => boolean;
  onActivate: () => void;
  onSearch: () => void;
  searching: boolean;
  /** X on the selected row, when it has a preview (the screensaver). */
  onPreview?: () => void;
  children: React.ReactNode;
}) {
  useInput((action) => {
    if (action === "y" || action === "search") { onSearch(); return; }
    if (action === "lt" || action === "rt") return onCategory(action === "lt" ? -1 : 1);
    if (zone === "categories") {
      if (action === "b") return onBack();
      if (action === "up" || action === "down") return onCategory(action === "up" ? -1 : 1);
      if (action === "a" || action === "right") return onEnter();
      if (action === "left") return "edge";
      return false;
    }
    if (action === "up" || action === "down") return onRow(action === "up" ? -1 : 1);
    if (action === "left" || action === "right") return onRow(action === "left" ? -1 : 1, true);
    if (action === "b") return onLeave();
    if (action === "a") { onActivate(); return "silent"; }
    if (action === "x" && onPreview) { onPreview(); return; }
    return false;
  }, Layer.view, active);
  const hasOrigin = useSettingsRoute((state) => state.origin !== null);
  useHints(searching ? [["a", "Select"], ["y", "Search settings"], ["b", "Clear search"], ["home", "Control Center"]]
    : zone === "categories" ? hasOrigin ? [["a", "Open"], ["y", "Search settings"], ["b", "Back"], ["home", "Control Center"]]
    : [["a", "Open"], ["y", "Search settings"], ["home", "Control Center"]]
    : [["a", "Select"], ...(onPreview ? [["x", "Preview"] as ["x", string]] : []), ["y", "Search settings"], ["b", "Back"], ["home", "Control Center"]], Layer.view, active);
  return <>{children}</>;
}
