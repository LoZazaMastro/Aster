export type Source = "steam" | "epic" | "gog" | "xbox" | "ubisoft" | "amazon" | "ea" | "battlenet" | "itch" | "custom";

export interface Art {
  cover: string[];
  squareCover?: string[];
  hero: string[];
  logo: string[];
  icon: string[];
  launchBackground?: string;
}

export interface Achievements {
  unlocked: number;
  /** 0 when the store doesn't say: Xbox leaves it out for many newer titles. */
  total: number;
  percent: number;
  /** Xbox only. */
  gamerscore?: number | null;
  gamerscoreTotal?: number | null;
}

export interface Achievement {
  name: string;
  description: string;
  icon?: string | null;
  unlocked: boolean;
  unlockedAt?: number | null;
  /** Share of players who have it, in percent. */
  rarity?: number | null;
  gamerscore?: number | null;
  /** Counted progress of a locked achievement, when the store reports it (Xbox «12 / 50»). */
  progress?: { current: number; target: number } | null;
  /** Locked and meant to stay a surprise. */
  secret: boolean;
}

export interface Game {
  id: string;
  source: Source;
  sourceId: string;
  name: string;
  installDir?: string | null;
  art: Art;
  customCover?: boolean;
  steamAppId?: number | null;
  steamFamilyCopies?: number;
  steamFamilyPoolSize?: number;
  steamLicenseRevoked?: boolean;
  catalogEditionId?: number;
  playtimeMinutes: number;
  lastPlayed?: number | null;
  addedAt?: number | null;
  installedAt?: number | null;
  favorite: boolean;
  hidden: boolean;
  sizeBytes?: number | null;
  /** False for games an account owns but this device hasn't installed. */
  installed: boolean;
  managedInstall?: boolean;
  achievements?: Achievements | null;
  emulatorAchievements?: "rpcs3" | "shadps4" | "vita3k" | "xenia";
  emulationPlatform?: string | null;
  emulationProfileId?: string | null;
  emulationAssociationId?: number | null;
  /** The console of the associated record, when the player picked one of another console than the game's own. */
  emulationAssociationPlatform?: string | null;
  /** Game Pass collections the game is in: "new", "leaving", "popular", "eaplay". */
  tags?: string[];
  /** Store categories, in the catalog's language. */
  genres?: string[];
  /** What it costs on the Steam store, for games from its lists; "Free" for free ones. */
  price?: string | null;
  /** Percent off that price right now. */
  discount?: number | null;
  /** "app" for programs and sites on the Apps tab; games leave it out. */
  kind?: "app" | null;
  /** An app's tile colour, its own where the app has one. */
  color?: string | null;
  /** The site an app opens, for sites added as apps. */
  site?: string | null;
  /** When it came out ("2025-11-04", "2025-11" or "2025"), where Aster already has it on file. */
  releaseDate?: string | null;
  /** «Sort as», as in Steam: only alphabetical order reads it, it is never shown as the title. */
  sortAs?: string | null;
  /** The player's own one-line note («Tag»), shown over the cover when the game is selected. */
  userTag?: string | null;
}

/** Something to add on the Apps tab: an app from the Start menu, or a site. */
export interface AppChoice {
  name: string;
  /** What Windows launches it by: a Start menu app id, or the site's address. */
  target: string;
  /** A Microsoft Store app, a program, a site a browser installed as an app, or a site. */
  kind: "store" | "desktop" | "web" | "site";
  icon?: string | null;
  color?: string | null;
}

export interface StoreShelf {
  id: string;
  title: string;
  games: Game[];
}

/** The Steam store's front page and the genres to filter it by. */
export interface StoreHome {
  shelves: StoreShelf[];
  genres: { tag: number; name: string }[];
}

export interface StorePage {
  games: Game[];
  more: boolean;
}

/** A way to buy a game, as the Store sells it where the player is. */
export interface Edition {
  id: string;
  title: string;
  /** Empty when it isn't on sale here. */
  price: number | null;
  was: number | null;
  currency: string | null;
  /** What's inside a bundle: having all of it is as good as having the bundle. */
  parts: string[];
}

export interface Editions {
  /** The product with the files, which is what installs: many editions have none of their own. */
  game: string;
  pfn: string;
  title: string;
  editions: Edition[];
}

export interface StoreHit {
  game: Game;
  price: number | null;
  was: number | null;
  currency: string | null;
}

/** What the install dialog offers for a library game. */
export interface StoreInstallOptions {
  steamLibraries?: { location: string; freeBytes: number | null; isDefault: boolean }[];
  /** The suggested game folder: Aster puts the game in `<store>\<id>` inside it. */
  location: string;
  freeBytes?: number | null;
  /** Language codes like "it-IT"; empty when the store has nothing to choose. */
  languages: string[];
  language?: string | null;
  /** A paused download keeps the language it started with. */
  languageLocked?: boolean;
  /** Bytes on disk for each offered language, when the store publishes sizes. */
  sizeByLanguage?: Record<string, number>;
  /** True when only the chosen language is downloaded (GOG); false when the game gets it at launch (Epic). */
  downloadsLanguage: boolean;
  sizeBytes?: number | null;
  /** Bytes an interrupted download of the game already has in `location`. */
  partialBytes?: number | null;
}

/** The install dialog's answer. */
export interface StoreInstallChoice {
  location?: string;
  language?: string;
  xboxVolumeId?: string;
  /** The game's program, picked in its folder after a download whose own wasn't found. */
  program?: string;
  /** The store's own client installs it: chosen by the player, or Aster's own install didn't work. */
  client?: boolean;
}

export interface XboxInstallVolume {
  id: string;
  path: string;
  freeBytes: number;
  isDefault: boolean;
}

export interface InstallProgress {
  /** One-based within a store, excluding the operation already running. */
  queuePosition?: number;
  steamControls?: boolean;
  /** Current eligibility for canceling a live Steam install. Queued requests are checked separately. */
  steamCancelable?: boolean;
  id: string;
  update?: boolean;
  updateSource?: "steam" | "epic" | "gog" | "ubisoft" | "amazon" | "xbox" | "battlenet" | "ea";
  /** An update-queue transfer that brings DLC, not the game's update. */
  content?: "dlc";
  state: "pending" | "client" | "downloading" | "installing" | "paused" | "canceling" | "done" | "canceled" | "error" | "untracked";
  percent: number;
  /** Bytes so far and in all; 0 until Windows knows. */
  downloaded: number;
  total: number;
  /** Bytes per second, worked out here from one report to the next. */
  speed?: number;
  at?: number;
  error?: string | null;
  /** Stable code of `error` (src-tauri/src/failure.rs), e.g. "steam.license_revoked". Decide on this, never on the words. */
  errorCode?: string;
  /** What the store is doing within `state` when it says more: checking files, or waiting to try again. */
  phase?: "verifying" | "retrying";
  /** While "retrying": when the next try starts (Unix ms), for the countdown. */
  retryAt?: number;
}

export interface CustomGameLocation {
  path: string;
  browseFrom: string | null;
}

export interface PickEntry {
  name: string;
  path: string;
  kind: "drive" | "place" | "dir" | "exe" | "lnk" | "url" | "bat" | "image" | "audio" | "file";
  size?: number | null;
}

export interface Listing {
  path: string | null;
  parent: string | null;
  entries: PickEntry[];
}

export type ArtKind = "cover" | "square_cover" | "hero" | "logo" | "icon";

export interface SavedGameArtwork {
  games: Game[];
  affectedIds: string[];
  previous: string[];
  picked: string | null;
}

export interface ArtChoices {
  /** The image picked before, if any: an https URL or a copied file. */
  picked: string | null;
  options: import("./artworkFilters").ArtworkOption[];
  /** Whether a SteamGridDB key is set; without one there's nothing to choose from. */
  connected: boolean;
  next?: string | null;
  fingerprint?: string | null;
}

export interface Suggestion {
  name: string;
  path: string;
  target: string;
}

export interface AccountsStatus {
  steam: { user: string | null; connected: boolean; revision?: number; owned: number };
  xboxGamertag: string | null;
  /** Signed in before 1.1.1: one more sign-in lists the games bought and never started. */
  xboxSignInAgain?: boolean;
  discordLinked?: boolean;
}

export interface Settings {
  sources: Record<Exclude<Source, "custom">, boolean>;
  steamgriddbKey: string;
  sounds: boolean;
  minimizeOnLaunch: boolean;
  trailers: boolean;
  /** Interface language id; "" follows Windows. */
  language: string;
  /** Show the Game Pass tab. */
  gamePass: boolean;
  aster?: AsterSettings;
}

export type HeroMode = "fit" | "full";
export type ThemeMode = "dark" | "light";
export type BuiltinTab = "home" | "tonight" | "apps" | "library" | "emulation" | "steam" | "gamepass" | "xboxstore" | "music" | "spotify" | "youtubeMusic" | "streaming" | "news" | "discord" | "settings";
export type TabRuleKind = "title" | "source" | "installed" | "favorite" | "played" | "unplayed" | "tag" | "folder" | "minutes" | "size";
export type TabRule = { kind: TabRuleKind; value?: string; exclude?: boolean };
export type CustomTab = { id: string; name: string; hidden?: boolean; match: "all" | "any"; rules: TabRule[] };
export type HomeMedia = "music" | "spotify" | "youtubeMusic" | "streaming" | "news";
export interface MusicFolder {
  id: string;
  path: string;
  name: string;
  icon?: string;
  onHome?: boolean;
}
export type WidgetId = "activity" | "weather" | "news" | "music" | "audio" | "apps" | "notifications" | "discord" | "steamFriends";
export type GuideId = "navigation" | "control-center-widgets" | "control-center" | "window-dashboard" | "game-music" | "launch-window" | "artwork" | "settings" | "library" | "keyboard";
export interface EmulationGraphicsPreferences {
  graphics: "original" | "sharp" | "max";
  widescreen: boolean;
  crt: boolean;
}

export type EmulationAudioLayout = "stereo" | "surround51" | "surround71";

export interface EmulationPreferences extends EmulationGraphicsPreferences {
  roots: string[];
  libraryRemoved?: boolean;
  reviewedRoots?: string[];
  audioLayout?: EmulationAudioLayout;
  enabled?: Record<string, boolean>;
  excluded?: string[];
  titles?: Record<string, string>;
  verifiedTitles?: Record<string, string>;
  reviewCatalog?: Record<string, { id: number; console: string; title: string; year?: number | null;
    artwork?: { covers: string[]; square_covers?: string[]; backgrounds: string[]; logos: string[] } }>;
  assignments?: Record<string, string>;
  associations?: Record<string, { platform: string; databaseId: number }>;
  reviewArtwork?: Record<string, Partial<Record<Exclude<ArtKind, "icon">, string>>>;
  /** Andrea (E20): consoles whose ROM folder is checked at startup; a missing entry means on. */
  autoRescan?: Record<string, boolean>;
  /** «Scan automatically for new consoles»; missing means on. */
  autoDetectConsoles?: boolean;
  /** Consoles the player answered «Not now» to. */
  dismissedConsoles?: string[];
}

export interface AsterSettings {
  emulation?: EmulationPreferences;
  completedGuides?: GuideId[];
  showCoverStore?: boolean;
  showCoverFavorite?: boolean;
  showCoverGamePass?: boolean;
  /** Darkens the covers of owned games that are not installed. On unless set to false. */
  dimUninstalled?: boolean;
  /** PC games: portrait or square covers. */
  gameCoverShape?: "portrait" | "square";
  /** The emulation library only, on its own: each console's original box, or square covers. Original unless set. */
  emulationCoverShape?: "original" | "square";
  showGameDetailsCover?: boolean;
  showDetailsTrailer?: boolean;
  homePinnedGames?: string[];
  homePinAddedAt?: Record<string, number>;
  /** Games taken off Home's row, with when (ms). One comes back once it is played or installed again after that. */
  homeRemovedAt?: Record<string, number>;
  gameDualSenseAsXbox?: Record<string, boolean>;
  /** The pad a game sees while the option above is on; absent means Xbox One. */
  gameXboxPadType?: Record<string, "xbox360">;
  gameHdr?: Record<string, boolean>;
  outputDisplay?: string;
  /** While Gaming Mode is on, `outputDisplay` is Windows' main display; the one before comes back on leaving. */
  outputMainInGaming?: boolean;
  /** Games whose window Aster leaves untouched (anti-cheat or compatibility). Off by default. */
  gameCompositorOff?: Record<string, boolean>;
  /** Apps that receive the controller as it is, without Aster's pointer and keyboard. */
  appPadControlOff?: Record<string, boolean>;
  gameLaunchOptions?: Record<string, string>;
  /** For a Steam game with more than one way to start: the ways Steam offered last, and the one always used. */
  steamLaunchWays?: Record<string, { options: string[]; always?: string }>;
  gamingModeDefault?: boolean;
  /** Lock Windows with its native sign-in screen whenever leaving Gaming Mode for the desktop. */
  gamingLockOnExit?: boolean;
  gamingModeHideShell?: boolean;
  gamingInputServices?: boolean;
  gamingStreamServices?: boolean;
  xboxGameBar?: boolean;
  /** Offer controller help in elevated game installers. Windows still handles elevation. */
  setupPad?: boolean;
  homeShortcut?: number;
  gamingCursorAutoHide?: boolean;
  gamingCursorDelay?: number;
  gamingStartupProcesses?: string[];
  theme?: ThemeMode;
  accent?: string;
  showCollectionCounts?: boolean;
  hiddenTabs?: BuiltinTab[];
  discordActivated?: boolean;
  discordLinks?: import("./discord").DiscordLink[];
  tabOrder?: string[];
  tabIcons?: Record<string, string>;
  tabs?: CustomTab[];
  hero?: HeroMode;
  heroByGame?: Record<string, HeroMode>;
  preferredGameTrailers?: Record<string, string>;
  artworkSources?: Partial<Record<ArtKind, import("./artworkFilters").ArtworkSourcePreference>>;
  artworkFilters?: Record<string, import("./artworkFilters").ArtworkFilters>;
  widgets?: WidgetId[];
  widgetsVersion?: number;
  weatherCity?: string;
  weatherImperial?: boolean;
  newsFeeds?: import("./components/controlCenterNews").NewsFeed[];
  newsTopics?: import("./components/controlCenterNews").NewsCategory[];
  interfaceMusic?: import("./interfaceMusic").InterfaceMusicSettings;
  interfaceSoundsVolume?: number;
  musicFolder?: string;
  musicFolders?: MusicFolder[];
  /** The folder of the last Epic, GOG or Amazon install: the install dialog suggests it again. */
  installFolder?: string;
  artistImageSearch?: boolean;
  musicAppMix?: boolean;
  musicMixChannels?: 6 | 8;
  musicEqualizer?: import("./musicEqualizer").MusicEqualizer;
  speakerTestLayout?: 2 | 6 | 8;
  speakerTestSound?: "Tone" | "Pulse" | "Chime";
  speakerTestVolume?: number;
  homeMedia?: Partial<Record<HomeMedia, { shown: boolean; icon?: string }>>;
  streamingAddons?: string[];
  ambient?: boolean;
  ambientSeconds?: number;
  ambientTrailers?: boolean;
  /** The on-screen keyboard's key arrangement. Missing means the one of the interface language. */
  keyboardLayout?: import("./controllerKeyboardLayout").KeyboardLayout;
  /** In-game notices are announced to screen readers. On unless set to false. */
  readNoticesAloud?: boolean;
  /** Starting a track from a music page opens the Now playing screen. Off unless chosen. */
  musicAutoStage?: boolean;
}

/** What a bundle is made of: the "main" game, its "launcher", another "game", or an "addon". */
export interface BundleItem {
  id: string;
  title: string;
  kind: "main" | "launcher" | "game" | "addon";
  size?: number | null;
}

export interface Video {
  /** Stream manifest, video file or trusted YouTube watch URL. */
  url: string;
  thumb?: string | null;
  title?: string | null;
}

export interface Details {
  /** The store supplied a suitable age rating for this exact edition. */
  familySafe?: boolean;
  /** A catalog game's logos, looked up on first view. */
  logo?: string[];
  videos?: Video[];
  /** How it plays: single player, co-op, controller support. */
  features?: string[];
  /** A bundle's parts, when some can be left out of the install. */
  items?: BundleItem[];
  description?: string | null;
  /** Null for games the Store hasn't filed yet, like ones still to come out. */
  genres?: string[] | null;
  developers?: string[] | null;
  publishers?: string[] | null;
  releaseDate?: string | null;
  metacritic?: number | null;
  /** Players' rating, 0–100: Steam's positive reviews, the Store's stars. */
  userScore?: number | null;
  screenshots: string[];
  background?: string | null;
  /** URL of the main trailer. */
  trailer?: string | null;
  /** For a game added from the PC: which catalog each field came from (local_metadata.rs). */
  metadataSources?: Record<string, string>;
}

export interface Running {
  id: string;
  startedAt: number;
  detected: boolean;
}

/** Control center state; whatever the device lacks is left out. */
export interface Quick {
  volume?: number | null;
  muted: boolean;
  brightness?: number | null;
  wifi?: { connected: boolean; name?: string | null; signal?: number | null } | null;
}

export type AudioDeviceKind = "output" | "input";
export type AudioEndpoint = { id: string; name: string };
export type SpatialAudio = { selected: string; options: { id: string; label: string }[] };
export interface AudioEndpoints {
  outputs: AudioEndpoint[];
  inputs: AudioEndpoint[];
  currentOutput?: string | null;
  spatial?: SpatialAudio | null;
  currentInput?: string | null;
  microphone?: number | null;
  outputChannels?: number | null;
  outputChannelMask?: number | null;
}

export interface Power {
  hasBattery: boolean;
  percent?: number | null;
  charging: boolean;
}

