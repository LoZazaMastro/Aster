import type { AccountsStatus, Achievement, AppChoice, ArtChoices, ArtKind, AudioDeviceKind, AudioEndpoints, CustomGameLocation, Details, Editions, Game, InstallProgress, Listing, StoreInstallChoice, StoreInstallOptions, PickEntry, Power, Quick, Running, SavedGameArtwork, Settings, StoreHit, StoreHome, StorePage, StoreShelf, Suggestion, XboxInstallVolume } from "./types";
import { mockApi } from "./mock";
import type { SpatialAudio } from "./types";
import { steamLanguage } from "./i18n";

/** True inside the Tauri shell; false in a plain browser, where the mock library stands in. */
import { folderPreview, previewFolderRequest } from "./folderPreview";

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd, args);
}

export function steamFriendActivity(appid: number) {
  type Friends = [string[], string[]];
  return isTauri ? call<Friends>("steam_friend_activity", { appid }) : Promise.resolve<Friends>([[], []]);
}

export function steamFamilyActivity() {
  return isTauri ? call<Record<string, string[]>>("steam_family_activity") : Promise.resolve({});
}

export type IgnHit = { slug: string; title: string; year?: number | null; cover?: string | null; details: Partial<Details> };
export type MetadataSourceHit = { key: string; title: string; year?: number | null; cover?: string | null; details: Partial<Details> };
export type PlayStationHit = { id: string; title: string; year?: number | null; cover?: string | null; details: Partial<Details> };
export type XboxOwnership = "owned" | "pass" | "none";

type LaunchHold = "keys" | "pad" | "reset" | "dismiss";

export interface Api {
  getLibrary(rescan: boolean, localOnly?: boolean): Promise<Game[]>;
  resolveArt(): Promise<boolean>;
  /** Sizes install folders whose store reports none; true when any changed. */
  measureSizes(): Promise<boolean>;
  getDetails(id: string, requestId?: number): Promise<Details | null>;
  /** Every PC Game Pass game, in `language` like "en-us"; refreshed by the backend once a day. */
  gamepassCatalog(language: string): Promise<Game[]>;
  /** Installs a Game Pass game through Windows' Store installer; "install-progress" follows it. */
  /** `chosen` installs only these parts of a bundle. */
  installGame(id: string, chosen?: string[], options?: StoreInstallChoice): Promise<void>;
  /** The install dialog's choices for an Epic, GOG or Amazon game: folder, languages, size. */
  storeInstallOptions(id: string, language: string): Promise<StoreInstallOptions>;
  /** The folder of a download that finished without its program; null when there is none. */
  installProgramFolder(id: string): Promise<string | null>;
  /** Free space for a folder picked in the install dialog; nothing when Windows can't say. */
  installLocationSpace(path: string): Promise<number | null>;
  xboxInstallVolumes(id: string): Promise<XboxInstallVolume[]>;
  startXboxUpdate(id: string): Promise<void>;
  startManagedUpdate(gameId: string, expectedVersion: string): Promise<void>;
  startSteamUpdate(id: string): Promise<void>;
  /** Checks a Steam game's files with Aurelia's Steam session and repairs what differs; progress comes as
   *  "install-progress", the result as "steam-files-checked". */
  steamVerifyGame(id: string): Promise<void>;
  /** Puts these updates in Steam's own queue now, scheduled ones included; answers the ids Steam took. */
  queueSteamUpdates(ids: string[]): Promise<string[]>;
  /** Resumes a download Steam has paused. */
  resumeSteamTransfer(id: string): Promise<void>;
  steamInstallCancelable(id: string): Promise<boolean>;
  steamInstallWithdrawal(id: string): Promise<string | null>;
  cancelSteamInstall(id: string, queuedOnly: boolean, withdrawal?: string): Promise<void>;
  /** Width to height of each console's boxes, measured on the covers Aster saved, by console id. */
  emulationCoverAspects(): Promise<Record<string, number>>;
  cancelInstall(id: string): Promise<void>;
  /** Installs still under way. */
  installs(): Promise<InstallProgress[]>;
  /** Store product ids of the installs Windows has under way, whoever started them. */
  installsUnderWay(): Promise<string[]>;
  /** Whether a catalog game is on the player's Microsoft account; null when the Store can't say. */
  installAccess(id: string): Promise<boolean | null>;
  /** Removes an installed game; "game-uninstalled" says when it's gone. True: its store was opened, and finishes it. */
  uninstallGame(id: string): Promise<boolean>;
  /** Moves a game Aster installed into `destination`; progress comes as the window event "aster:game-move-progress". */
  moveInstalledGame(id: string, destination: string): Promise<void>;
  /** Stops a move under way; the game stays where it was. */
  cancelGameMove(id: string): Promise<boolean>;
  /** Where an installed game can move to: its store's other libraries, or other drives. Rejects when it can't move. */
  moveDestinations(id: string): Promise<MoveDestination[]>;
  /** The PC's drives with their free and total space. */
  installedDrives(): Promise<InstalledDrive[]>;
  /** The game's achievements from the Steam or Xbox account it came from. */
  getAchievements(id: string): Promise<Achievement[]>;
  /** A Steam game's last confirmed list kept on this PC, shown while getAchievements runs. Null when there is none. */
  getCachedAchievements(id: string): Promise<Achievement[] | null>;
  setFlag(id: string, flag: "favorite" | "hidden", value: boolean): Promise<void>;
  getSettings(): Promise<Settings>;
  saveSettings(settings: Settings): Promise<void>;
  addCustomGame(path: string, name?: string, target?: string): Promise<Game[]>;
  renameGame(id: string, name: string): Promise<Game[]>;
  setSortName(id: string, name: string): Promise<Game[]>;
  setGameTag(id: string, tag: string): Promise<Game[]>;
  customGameLocation(id: string): Promise<CustomGameLocation>;
  setCustomGameLocation(id: string, path: string): Promise<Game[]>;
  /** The file a game starts from, when Aster knows it: a local game's launch file or a store game's executable. */
  gameExecutable(id: string): Promise<string | null>;
  /** Folders and launchable files, or with `images` folders and pictures. */
  listDir(path: string | null, images?: boolean, audio?: boolean, allFiles?: boolean): Promise<Listing>;
  createFolder(parent: string, name: string): Promise<PickEntry>;
  /** A small copy of a picture the file browser lists, as a data URL; null when it can't be read. */
  imagePreview(path: string): Promise<string | null>;
  /** SteamGridDB's art of one kind for a game, and what was picked before. */
  artChoices(id: string, kind: ArtKind, savedOnly?: boolean, filters?: import("./artworkFilters").ArtworkFilters, query?: string, productId?: string, cursor?: string): Promise<ArtChoices>;
  /** An https URL or an image file as the game's art; null goes back to the store's. */
  setArt(id: string, kind: ArtKind, src: string | null, importLink?: boolean): Promise<SavedGameArtwork>;
  /** Any artwork as the vertical or square cover, cut to that shape from its centre. */
  setArtForced(id: string, kind: "cover" | "square_cover", src: string): Promise<SavedGameArtwork>;
  appSuggestions(): Promise<Suggestion[]>;
  /** Apps in the Start menu and sites to offer on the Apps tab, leaving out what's there already. */
  appChoices(): Promise<AppChoice[]>;
  /** Adds an app from the last list `appChoices` gave, by what launches it. */
  addApp(target: string): Promise<Game[]>;
  /** Adds a program, shortcut, .url or batch file picked from the file system. */
  addAppFile(path: string): Promise<Game[]>;
  removeApp(id: string): Promise<Game[]>;
  switchToGame(id: string): Promise<boolean>;
  /** Saves the use of an app Aster shows itself (YouTube's TV page), which never goes through launchGame. */
  appOpenedInAster(id: string): Promise<void>;
  removeCustomGame(id: string): Promise<Game[]>;
  launchGame(id: string, curtainHoldMs?: number | null, curtainMinMs?: number | null, onHold?: (signal: LaunchHold, elapsedMs: number) => void): Promise<void | "superseded" | "running">;
  closeGame(id: string): Promise<void>;
  runningGames(): Promise<Running[]>;
  /** Whether an app's window is in front, which keeps the pad away from Aster behind it. */
  appInFront(): Promise<boolean>;
  openGameFolder(id: string): Promise<void>;
  powerStatus(): Promise<Power>;
  quickStatus(): Promise<Quick>;
  audioEndpoints(): Promise<AudioEndpoints>;
  setAudioEndpoint(kind: AudioDeviceKind, id: string): Promise<AudioEndpoints>;
  setSpatialAudio(endpointId: string, expected: string, format: string): Promise<SpatialAudio>;
  setVolume(level: number, endpointId?: string): Promise<void>;
  setMicrophoneVolume(level: number, endpointId?: string): Promise<void>;
  setBrightness(level: number): Promise<number>;
  powerAction(action: "sleep" | "shutdown" | "restart" | "desktop" | "fullscreen" | "quit" | "quit_to_desktop"): Promise<void>;
  fullScreenMode(): Promise<FullScreenMode>;
  getAutostart(): Promise<boolean>;
  setAutostart(on: boolean): Promise<void>;
  on(event: GameEvent, cb: (payload: unknown) => void, registered?: (ready: Promise<void>) => void): () => void;
  log(level: "info" | "warn" | "error", message: string): void;
  accountsStatus(): Promise<AccountsStatus>;
  /** Opens Steam's sign-in page; resolves once signed in and the account's games are in. */
  steamSignIn(): Promise<AccountsStatus>;
  /** Opens Microsoft's sign-in page; resolves once signed in to Xbox Live. */
  xboxSignIn(): Promise<AccountsStatus>;
  disconnectAccount(service: "steam" | "xbox"): Promise<AccountsStatus>;
  openUrl(url: string): Promise<void>;
  /** Asks Steam about the library's Steam games; whether anything changed. */
  resolveSteamFacts(): Promise<boolean>;
  steamStoreHome(): Promise<StoreHome>;
  steamTrending(): Promise<{ appId: number; name: string }[]>;
  connectedControllers(): Promise<ConnectedController[]>;
  bluetoothScan(): Promise<void>;
  bluetoothScanStop(): Promise<void>;
  bluetoothPair(id: string): Promise<void>;
  bluetoothUnpair(id: string): Promise<void>;
  bluetoothPin(pin: string | null): Promise<void>;
  networkStatus(): Promise<NetworkStatus>;
  networkDetails(id: string): Promise<NetworkDetails>;
  networkWifi(on: boolean): Promise<void>;
  networkNearby(scan: boolean): Promise<{ blocked: boolean; networks: NearbyNetwork[] }>;
  networkJoin(request: { name: string; id?: string; security?: string; password?: string }): Promise<void>;
  networkPassword(id: string, password: string): Promise<void>;
  networkConnect(id: string): Promise<void>;
  networkDisconnect(id: string): Promise<void>;
  networkForget(id: string): Promise<void>;
  networkAutoConnect(id: string, on: boolean): Promise<void>;
  networkRandomAddress(id: string, mode: string): Promise<void>;
  networkMetered(id: string, on: boolean): Promise<void>;
  networkPrivate(id: string, isPrivate: boolean): Promise<void>;
  networkAddress(id: string, change: { automatic: boolean; ip: string; mask: string; gateway: string; dnsAutomatic: boolean; dns: string[] }): Promise<void>;
  networkLocationSettings(): Promise<void>;
  steamStorePage(list: string, tag: number | null, start: number): Promise<StorePage>;
  openXboxStore(product: string): Promise<void>;
  xboxEditions(id: string, language: string): Promise<Editions | null>;
  editionOnAccount(id: string, parts: string[]): Promise<boolean | null>;
  /** Xbox library games in the PC Game Pass catalog, by game id: bought ("owned"), through Game Pass ("pass") or neither. */
  xboxOwnership(): Promise<Record<string, XboxOwnership>>;
  /** Whether the Microsoft account has PC Game Pass or Game Pass Ultimate; null when the Store can't say. */
  gamePassSubscription(): Promise<boolean | null>;
  xboxStoreSearch(query: string, language: string): Promise<StoreHit[]>;
  steamStoreSearch(query: string): Promise<Game[]>;
  /** IGN game search for the metadata editor; each hit carries the fields its result already has. */
  ignMetadataSearch(query: string): Promise<IgnHit[]>;
  /** The fields from an IGN game page (description, developers, publishers, genres, release date). */
  ignMetadataDetails(slug: string): Promise<Partial<Details>>;
  /** PlayStation Store game search for the association picker; `language` like "it-IT". */
  playstationMetadataSearch(query: string, language: string): Promise<PlayStationHit[]>;
  /** Nintendo, GOG, Epic, LaunchBox or Wikipedia game search for the association picker. */
  metadataSourceSearch(source: "nintendo" | "gog" | "epic" | "igdb" | "launchbox" | "wikipedia", query: string, language: string): Promise<MetadataSourceHit[]>;
  xboxStoreHome(language: string): Promise<StoreShelf[]>;
  xboxStorePage(list: string, genre: string | null, page: number, language: string): Promise<StorePage>;
  readClipboard(): Promise<string>;
  appVersion(): Promise<string>;
  /** The version of a newer release, or null when up to date. */
  checkUpdate(): Promise<string | null>;
  /** Downloads the release found by checkUpdate, reporting bytes as they come, waits for
   *  `beforeInstall`, then installs it and restarts into it: on Windows the installer closes
   *  Aster itself. */
  installUpdate(onProgress: (downloaded: number, total: number | null) => void, beforeInstall: () => Promise<void>): Promise<void>;
  /** Marks an update as under way, right before the installer starts and closes Aster. */
  beginUpdate(version: string): Promise<void>;
  /** The update failed before the installer ran. */
  endUpdate(): Promise<void>;
  /** The version being installed, when Xbox mode opened Aster again while an update installs. */
  updateInProgress(): Promise<string | null>;
}

export type GameEvent = "aster-pad-elsewhere" | "aster-pad-power-off-failed" | "aster-pad-control-toggle" | "game-started" | "game-achievement-unlocked" | "game-message-closed" | "notice-overlay-deferred" | "discord-notification" | "steam-license-error" | "game-launch-client" | "game-curtain-released" | "game-window-ready" | "game-stopped" | "game-launch-timeout" | "game-not-responding" | "steam-sign-in-lost" | "ubisoft-sign-in-lost" | "xbox-sign-in-lost" | "ubisoft-connect-unavailable" | "ubisoft-files-checked" | "steam-update-ready" | "steam-dlc-ready" | "game-dlcs" | "steam-files-checked" |"emulator-startup-failed" | "emulator-startup-released" | "install-progress" | "game-uninstalled" | "linked-library-refreshed" | "cover-cache-updated" | "cloud-saves" | "front-app" | "app-focus-returned" | "aster-bluetooth-found" | "aster-bluetooth-lost" | "aster-bluetooth-scan" | "aster-bluetooth-pin";

export interface InstalledDrive { root: string; name: string; freeBytes: number | null; totalBytes: number | null }
/** A place a game can move to; `path` is what moveInstalledGame takes. */
export interface MoveDestination { path: string; label: string; freeBytes: number | null }

export interface FullScreenMode { active: boolean; canSwitch: boolean }

/** Request 104: a game controller connected to the PC, of any kind and over any link. */
export interface ConnectedController {
  id: string;
  name: string;
  vendorId: number;
  productId: number;
  kind: "gamepad" | "wheel" | "flightStick" | "arcadeStick" | "guitar" | "other";
  connection: "bluetooth" | "wireless" | "wired";
  /** The paired Bluetooth device behind it: what unpairing needs. */
  bluetoothId: string | null;
}
export type NearbyDeviceKind = "gamepad" | "keyboard" | "mouse" | "headphones" | "headset" | "speaker" | "microphone" | "phone" | "computer" | "watch" | "tv" | "printer" | "other";
export interface NearbyDevice { id: string; name: string; kind: NearbyDeviceKind }
/** Settings → System → Internet connection. `wifi` is null on a PC without a Wi-Fi adapter. */
export interface NetworkStatus { wifi: { on: boolean; switchable: boolean } | null; networks: Network[] }
export interface Network {
  id: string; kind: "wifi" | "ethernet"; name: string; state: "internet" | "local" | "disconnected" | "off";
  signal: number | null;
  /** Set by an organization: Windows lets nobody change or forget it. */
  managed: boolean;
}
export interface NetworkAddress {
  automatic: boolean; ip: string | null; mask: string | null; gateway: string | null; dnsAutomatic: boolean; dns: string[];
  ipv6: string | null; mac: string | null; speed: number;
}
export interface NetworkDetails {
  autoConnect: boolean | null; metered: boolean | null; category: "private" | "public" | "domain" | null; randomAddress: "off" | "on" | "daily" | null;
  security: string | null; hasPassword: boolean; address: NetworkAddress | null; adapter: string | null;
}
export interface NearbyNetwork {
  id: string; name: string; signal: number; security: "open" | "owe" | "wpa" | "wpa2" | "wpa3" | "unsupported"; saved: string | null; connected: boolean;
}
/** display: type the code on the device · confirm: check it matches · enter: the device shows a code to type here */
export interface BluetoothPin { mode: "display" | "confirm" | "enter"; pin: string | null; name: string }

let pendingUpdate: import("@tauri-apps/plugin-updater").Update | null = null;

// GitHub can take the connection and then never answer, and the updater has no deadline of its
// own: the check would spin forever, and the update screen, where nothing can be pressed, stay up.
const CHECK_TIMEOUT = 20_000;
/** The whole download. It has to be set: without it the download inherits the check's. */
const DOWNLOAD_TIMEOUT = 15 * 60_000;
/** No bytes for this long, and the update screen gives up long before DOWNLOAD_TIMEOUT. */
const DOWNLOAD_STALL = 30_000;

export async function dismissNativeCurtain(id: string) {
  if (isTauri) await call("dismiss_launch_curtain", { id }).catch(() => {});
}

const tauriApi: Api = {
  getLibrary: (rescan, localOnly) => call("get_library", { rescan, localOnly }),
  resolveArt: () => call("resolve_art"),
  measureSizes: () => call("measure_sizes"),
  getDetails: (id, requestId) => call("get_details", { id, language: steamLanguage(), requestId }),
  gamepassCatalog: (language) => call("gamepass_catalog", { language }),
  installGame: (id, chosen, options) => call("install_game", { id, chosen, options }),
  storeInstallOptions: (id, language) => call("store_install_options", { id, language }),
  installProgramFolder: (id) => call("install_program_folder", { id }),
  installLocationSpace: (path) => call("install_location_space", { path }),
  xboxInstallVolumes: (id) => call("xbox_install_volumes", { id }),
  startXboxUpdate: (id) => call("start_xbox_update", { id }),
  startManagedUpdate: (gameId, expectedVersion) => call("start_managed_update", { gameId, expectedVersion }),
  startSteamUpdate: (id) => call("start_steam_update", { id }),
  steamVerifyGame: (id) => call("steam_verify_game", { id }),
  queueSteamUpdates: (ids) => call("queue_steam_updates", { ids }),
  resumeSteamTransfer: (id) => call("resume_steam_transfer", { id }),
  steamInstallCancelable: (id) => call("steam_install_cancelable", { id }),
  steamInstallWithdrawal: (id) => call("steam_install_withdrawal", { id }),
  cancelSteamInstall: (id, queuedOnly, withdrawal) => call("cancel_steam_install", { id, queuedOnly, withdrawal }),
  emulationCoverAspects: () => call("emulation_cover_aspects"),
  cancelInstall: (id) => call("cancel_install", { id }),
  installs: () => call("installs"),
  installsUnderWay: () => call("installs_under_way"),
  installAccess: (id) => call("install_access", { id }),
  uninstallGame: (id) => call("uninstall_game", { id }),
  moveInstalledGame: (id, destination) => call("move_installed_game", { id, destination }),
  cancelGameMove: (id) => call("cancel_game_move", { id }),
  moveDestinations: (id) => call("move_destinations", { id }),
  installedDrives: () => call("installed_drives"),
  getAchievements: (id) => call("get_achievements", { id }),
  getCachedAchievements: (id) => call("get_cached_achievements", { id }),
  setFlag: (id, flag, value) => call("set_flag", { id, flag, value }),
  getSettings: () => call("get_settings"),
  saveSettings: (settings) => call("save_settings", { settings }),
  addCustomGame: (path, name, target) => call("add_custom_game", { path, name: name ?? null, target: target ?? null }),
  renameGame: (id, name) => call("rename_game", { id, name }),
  setSortName: (id, name) => call("set_sort_name", { id, name }),
  setGameTag: (id, tag) => call("set_game_tag", { id, tag }),
  customGameLocation: (id) => call("get_custom_game_location", { id }),
  setCustomGameLocation: (id, path) => call("set_custom_game_location", { id, path }),
  gameExecutable: (id) => call("get_game_executable", { id }),
  listDir: (path, images, audio, allFiles) => call("list_dir", { path, images: images ?? false, audio: audio ?? false, allFiles: allFiles ?? false }),
  createFolder: (parent, name) => call("create_folder", { parent, name }),
  imagePreview: (path) => call("image_preview", { path }),
  artChoices: (id, kind, savedOnly, filters, query, productId, cursor) => call("art_choices", { id, kind, savedOnly, filters, query, productId, cursor }),
  setArt: (id, kind, src, importLink) => call("set_art", importLink ? { id, kind, src, importLink } : { id, kind, src }),
  setArtForced: (id, kind, src) => call("set_art_forced", { id, kind, src }),
  appSuggestions: () => call("app_suggestions"),
  appChoices: () => call("app_choices"),
  addApp: (target) => call("add_app", { target }),
  addAppFile: (path) => call("add_app_file", { path }),
  removeApp: (id) => call("remove_app", { id }),
  switchToGame: (id) => call("switch_to_game", { id }),
  appOpenedInAster: (id) => call("app_opened_in_aster", { id }),
  removeCustomGame: (id) => call("remove_custom_game", { id }),
  launchGame: async (id, curtainHoldMs, curtainMinMs, onHold) => {
    const { Channel, invoke } = await import("@tauri-apps/api/core");
    const hold = new Channel<[LaunchHold, number]>(([signal, elapsed]) => onHold?.(signal, elapsed));
    return invoke<void | "superseded" | "running">("launch_game", {
      id, curtainHoldMs: curtainHoldMs ?? null, curtainMinMs: curtainMinMs ?? null, hold,
    });
  },
  closeGame: (id) => call("close_game", { id }),
  runningGames: () => call("running_games"),
  appInFront: () => call("app_in_front"),
  openGameFolder: (id) => call("open_game_folder", { id }),
  powerStatus: () => call("power_status"),
  quickStatus: () => call("quick_status"),
  audioEndpoints: () => call("audio_endpoints"),
  setAudioEndpoint: (kind, id) => call("set_audio_endpoint", { kind, id }),
  setSpatialAudio: (endpointId, expected, format) => call("set_spatial_audio", { endpointId, expected, format }),
  setVolume: (level, endpointId) => call("set_volume", { level, endpointId }),
  setMicrophoneVolume: (level, endpointId) => call("set_microphone_volume", { level, endpointId }),
  setBrightness: (level) => call("set_brightness", { level }),
  powerAction: (action) => call("power_action", { action }),
  fullScreenMode: () => call("full_screen_mode"),
  async getAutostart() {
    const { isEnabled } = await import("@tauri-apps/plugin-autostart");
    return isEnabled();
  },
  async setAutostart(on) {
    const m = await import("@tauri-apps/plugin-autostart");
    await (on ? m.enable() : m.disable());
  },
  log(level, message) {
    call("client_log", { level, message }).catch(() => {});
  },
  accountsStatus: () => call("accounts_status"),
  steamSignIn: () => call("steam_sign_in"),
  xboxSignIn: () => call("xbox_sign_in"),
  disconnectAccount: (service) => call("disconnect_account", { service }),
  openUrl: (url) => call("open_url", { url }),
  resolveSteamFacts: () => call("resolve_steam_facts", { language: steamLanguage() }),
  steamStoreHome: () => call("steam_store_home", { language: steamLanguage() }),
  steamTrending: () => call("steam_trending", { language: steamLanguage() }),
  connectedControllers: () => call("devices_controllers"),
  bluetoothScan: () => call("devices_bluetooth_scan"),
  bluetoothScanStop: () => call("devices_bluetooth_scan_stop"),
  bluetoothPair: (id) => call("devices_bluetooth_pair", { id }),
  bluetoothUnpair: (id) => call("devices_bluetooth_unpair", { id }),
  bluetoothPin: (pin) => call("devices_bluetooth_pin", { pin }),
  networkStatus: () => call("network_status"),
  networkDetails: (id) => call("network_details", { id }),
  networkWifi: (on) => call("network_wifi", { on }),
  networkNearby: (scan) => call("network_nearby", { scan }),
  networkJoin: (request) => call("network_join", { request }),
  networkPassword: (id, password) => call("network_password", { id, password }),
  networkConnect: (id) => call("network_connect", { id }),
  networkDisconnect: (id) => call("network_disconnect", { id }),
  networkForget: (id) => call("network_forget", { id }),
  networkAutoConnect: (id, on) => call("network_auto_connect", { id, on }),
  networkRandomAddress: (id, mode) => call("network_random_address", { id, mode }),
  networkMetered: (id, on) => call("network_metered", { id, on }),
  networkPrivate: (id, isPrivate) => call("network_private", { id, private: isPrivate }),
  networkAddress: (id, change) => call("network_address", { id, change }),
  networkLocationSettings: () => call("network_location_settings"),
  steamStorePage: (list, tag, start) => call("steam_store_page", { list, tag, start, language: steamLanguage() }),
  openXboxStore: (product) => call("open_xbox_store", { product }),
  xboxEditions: (id, language) => call("xbox_editions", { id, language }),
  editionOnAccount: (id, parts) => call("edition_on_account", { id, parts }),
  xboxOwnership: () => call("xbox_ownership"),
  gamePassSubscription: () => call("game_pass_subscription"),
  xboxStoreSearch: (query, language) => call("xbox_store_search", { query, language }),
  steamStoreSearch: (query) => call("steam_store_search", { query, language: steamLanguage() }),
  ignMetadataSearch: (query) => call("ign_metadata_search", { query }),
  ignMetadataDetails: (slug) => call("ign_metadata_details", { slug }),
  playstationMetadataSearch: (query, language) => call("playstation_metadata_search", { query, language }),
  metadataSourceSearch: (source, query, language) => call("metadata_source_search", { source, query, language }),
  xboxStoreHome: (language) => call("xbox_store_home", { language }),
  xboxStorePage: (list, genre, page, language) => call("xbox_store_page", { list, genre, page, language }),
  async readClipboard() {
    const { readText } = await import("@tauri-apps/plugin-clipboard-manager");
    return (await readText()) ?? "";
  },
  on(event, cb, registered) {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    const ready = import("@tauri-apps/api/event").then(async ({ listen }) => {
      const remove = await listen(event, (e) => { if (!cancelled) cb(e.payload); });
      if (cancelled) remove();
      else unlisten = remove;
    });
    registered?.(ready);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  },
  async appVersion() {
    const { getVersion } = await import("@tauri-apps/api/app");
    return getVersion();
  },
  async checkUpdate() {
    const { check } = await import("@tauri-apps/plugin-updater");
    const started = Date.now();
    try {
      pendingUpdate = await check({ timeout: CHECK_TIMEOUT });
    } catch (e) {
      // The updater's text for a timeout names the URL and not the reason.
      if (Date.now() - started >= CHECK_TIMEOUT - 1000) throw "GitHub isn't answering";
      throw e;
    }
    return pendingUpdate?.version ?? null;
  },
  beginUpdate: (version) => call("begin_update", { version }),
  endUpdate: () => call("end_update"),
  updateInProgress: () => call("update_in_progress"),
  async installUpdate(onProgress, beforeInstall) {
    const update = pendingUpdate;
    if (!update) return;
    let downloaded = 0;
    let total: number | null = null;
    await new Promise<void>((resolve, reject) => {
      // Rust goes on until DOWNLOAD_TIMEOUT; what it brings after this is simply not used.
      let stall = 0;
      const wait = () => {
        clearTimeout(stall);
        stall = window.setTimeout(() => reject("the download stopped"), DOWNLOAD_STALL);
      };
      wait();
      update
        .download(
          (e) => {
            wait();
            if (e.event === "Started") total = e.data.contentLength ?? null;
            else if (e.event === "Progress") downloaded += e.data.chunkLength;
            // All of it is in, whatever the server said the size would be: the installer is next.
            else total = downloaded;
            onProgress(downloaded, total);
          },
          { timeout: DOWNLOAD_TIMEOUT },
        )
        .then(resolve, reject)
        .finally(() => clearTimeout(stall));
    });
    await beforeInstall();
    // On Windows the installer closes the app itself and starts the new version.
    await update.install();
    const { relaunch } = await import("@tauri-apps/plugin-process");
    await relaunch();
  },
};

export const api: Api = isTauri ? tauriApi : folderPreview
  ? { ...mockApi, listDir: (path, images) => previewFolderRequest("folders", path, images) }
  : mockApi;

/** Local files go through Tauri's asset protocol; URLs pass through untouched. */
export function toSrc(path: string): string {
  if (/^(https?|data|blob|asset):/i.test(path)) return path;
  const internals = (window as unknown as { __TAURI_INTERNALS__?: { convertFileSrc(p: string, proto?: string): string } })
    .__TAURI_INTERNALS__;
  return internals ? internals.convertFileSrc(path, "asset") : path;
}
