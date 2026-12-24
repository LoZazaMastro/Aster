import { beginLaunchTransition, type LaunchTransition } from "./launchTransition";
import { measureStartup, startupMark } from "./startupTrace";
import { gamePassPartner, partnerLibrary } from "./gamePassPartners";
import { gameBusy, setGameBusy, waitForGameIdle } from "./gameIdle";
import { stampAppUse } from "./appOrder";
import { rememberActivityOrigin, type ActivityOrigin } from "./activityFlights";
import { create } from "zustand";
import { api, isTauri, type XboxOwnership } from "./api";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { activityProgress, trackActivityTransfer } from "./activityTransfers";
import { openAsterSettings } from "./settingsRoute";
import { announceAsterUpdate, firstSightOfUpdate, openAsterUpdates } from "./asterUpdate";
import type { EmulationScanProgress } from "./emulationCatalog";
import { withoutRemovedGameMedia, type MediaRemoval } from "./gameMediaSelection";
import { errorText, loadLanguage, locale, resolveLanguageId, steamLanguage, t } from "./i18n";
import { ACHIEVEMENT_PROVIDERS, notify, showWaitingAchievement, type AchievementProvider, type Notice, type NoticeMessage, type NotificationCategory, type NotificationTone } from "./notifications";
import { DEFAULT_SOUND_VOLUME, setSoundEnabled, setSoundVolume, sound } from "./sound";
import type { AccountsStatus, ArtKind, Editions, Game, InstallProgress, Running, SavedGameArtwork, Settings, StoreHome, StoreInstallChoice, StoreShelf } from "./types";
import { accentFor, baseTitle, DEFAULT_ACCENT, downloadComplete, money, SOURCE_NAME } from "./util";
import { emulationConsoleName } from "./components/EmulationConsoleMark";

import { canStopLauncherWait, externalInstall, launcherInstallFeedback, launcherTracksInstall, resumeExternalInstall, startBattlenetUpdate, startEaUpdate } from "./storeInstall";
import { linkUbisoftAccount } from "./asterApi";
import type { StoreUpdate, UpdateSource } from "./storeUpdates";

export type View = import("./types").BuiltinTab | `custom:${string}`;
export type Overlay = "menu" | "search" | null;

export interface Updating {
  version: string;
  downloaded: number;
  total: number | null;
  /** Seconds left before Aster closes for the installer, once the download is in. */
  restartIn: number | null;
}

export interface Launching {
  transition?: LaunchTransition;
  /** Identity of the original request, even after the tracker replaces its running row. */
  request?: Running;
  hideHold?: { device: "pad" | "keys"; started: number };
  id: string;
  phase: "starting" | "started" | "timeout" | "error";
  message?: string;
  /** The curtain has handed the screen to the game; Aster is still watching that it stays (E57). */
  revealed?: boolean;
  /** A launcher or configurator of this game has been on screen: the launch sound stays off. */
  page?: boolean;
}

interface State {
  games: Game[];
  /** The PC Game Pass catalog: games to install, not part of the library. */
  catalog: Game[];
  /** The Steam store's front page; null until it's in or without Steam. */
  steamStore: StoreHome | null;
  /** The Microsoft Store's front page. */
  xboxStore: StoreShelf[] | null;
  /** Games seen on the stores' lists, which the library doesn't have. */
  storeGames: Record<string, Game>;
  accounts: AccountsStatus | null;
  /** Settings is to open this store's sign-in. */
  signInAsk: "steam" | "xbox" | "discord" | null;
  /** Installs under way, by game id. */
  installs: Record<string, InstallProgress & { queuedLoanFor?: string | null }>;
  /** Whether catalog games are on the player's Microsoft account, as far as the Store says. */
  access: Record<string, boolean | null>;
  /** Xbox library games in the Game Pass catalog: bought, or played through Game Pass, by game id.
   *  Kept from the last run, so the library opens already sorted. */
  xboxOwned: Record<string, XboxOwnership>;
  /** A trailer is being watched full screen, so the background one holds still. */
  watching: boolean;
  appInFront: boolean;
  gameAssociationRevisions: Record<string, number>;
  /** The game whose download the player is being asked about cancelling. */
  cancelAsk: string | null;
  /** The Ubisoft game waiting for an account to install with (StoreAccountPrompt). */
  accountAsk: string | null;
  /** The game whose install dialog (folder and language) is open on its page. */
  installAsk: { id: string; packages?: string[]; anyway: boolean } | null;
  /** A second removal can start before the first store replies. */
  uninstalling: string[];
  loaded: boolean;
  scanning: boolean;
  settings: Settings | null;
  /** Games running now, oldest first, with a launch still waiting for its process. */
  running: Running[];
  launching: Launching | null;
  gameMenu: Game | null;
  /** The game menu was opened from Home's row: only then it offers «Remove from Home». */
  gameMenuFromHome: boolean;
  /** Games asked to close, until they're gone or Windows refuses. */
  closing: string[];
  failedEmulatorIds: string[];
  view: View;
  youtubeSiteOpen: boolean;
  youtubeSiteBackground: boolean;
  /** The Control Center opened with Home over the window manager: closing it goes back there. */
  centerOverDashboard: boolean;
  youtubeSiteVideo?: string;
  /** Andrea (E20): games of a console not set up yet were found at startup. */
  consoleOffer?: { platform: string; folder: string; count: number; paths?: string[] };
  emulationSetupCount?: number;
  emulationLoadingCount?: number;
  detailsId: string | null;
  detailsBackToSearch: boolean;
  resumeSearch: boolean;
  mediaFromHome: boolean;
  mediaFolderId: string | null;
  overlay: Overlay;
  focusId: string | null;
  /** The game the screensaver is showing, when it has moved on from the one in focus. */
  showcaseId: string | null;
  /** The screensaver is up and walking through the games. */
  showcaseOn: boolean;
  /** The game whose trailer is on screen in the screensaver: its name follows the picture, not the choice. */
  showcaseShownId: string | null;
  showcaseStoppedId: string | null;
  showcaseStoppedAt: number | null;
  /** A muted YouTube player preparing behind the trailer the screensaver is showing. */
  showcaseNextVideo: { id: string; status: "loading" | "ready" | "failed" } | null;
  /** The screensaver's game has no trailer and shows its picture: the trailer before it is not kept waiting. */
  showcaseStill: boolean;
  /** A plain sheet over the scene while a game is in front, so the Control Center opens and closes
   *  over the game without the Home ever showing behind it. */
  gameVeil: boolean;
  /** The game card selected right now on the tab in view; null on a tile that isn't a game. */
  selectedId: string | null;
  accent: string;
  /** Custom game whose name is being edited. */
  version: string;
  /** A newer release waiting to be installed from Settings. */
  update: string | null;
  /** The Settings button's check for updates is running. */
  checkingUpdate: boolean;
  /** The step of the first-run setup on screen, or null when it's closed. */
  setupStep: number | null;
  /** A newer release to offer once, as soon as nothing is in the way; null after an answer. */
  updateOffer: string | null;
  /** The update being downloaded and installed, for the screen that shows it. */
  updating: Updating | null;
}

export const useStore = create<State>(() => ({
  gameAssociationRevisions: {},
  youtubeSiteOpen: false,
  youtubeSiteBackground: false,
  centerOverDashboard: false,
  games: [],
  catalog: [],
  steamStore: null,
  xboxStore: null,
  storeGames: {},
  accounts: null,
  signInAsk: null,
  installs: {},
  access: {},
  xboxOwned: savedOwnership(),
  watching: false,
  appInFront: false,
  cancelAsk: null,
  accountAsk: null,
  installAsk: null,
  uninstalling: [],
  loaded: false,
  scanning: false,
  settings: null,
  running: [],
  launching: null,
  gameMenu: null,
  gameMenuFromHome: false,
  closing: [],
  failedEmulatorIds: [],
  view: "home",
  detailsId: null,
  detailsBackToSearch: false,
  resumeSearch: false,
  mediaFromHome: false,
  mediaFolderId: null,
  overlay: null,
  focusId: null,
  showcaseId: null,
  showcaseOn: false,
  showcaseShownId: null,
  showcaseStoppedId: null,
  showcaseStoppedAt: null,
  showcaseNextVideo: null,
  showcaseStill: false,
  gameVeil: false,
  selectedId: null,
  accent: DEFAULT_ACCENT,
  version: "",
  update: null,
  checkingUpdate: false,
  setupStep: null,
  updateOffer: null,
  updating: null,
}));

// Count every change, including a sign-out and return between two renders.
let steamAchievementRevision = 0;
export function steamAchievementSession() {
  return steamAchievementRevision;
}

// Only the order matters. A personal reading can confirm the same count
// while a previous library snapshot is still on its way.
let libraryReadOrder = 0;
let publishedLibraryRead = 0;
let pendingLibraryReads = 0;
const steamReadOrder = new Map<string, number>();
export function recordSteamAchievementRead(id: string) {
  if (pendingLibraryReads && libraryReadOrder > publishedLibraryRead) steamReadOrder.set(id, libraryReadOrder);
}

function finishLibraryRead() {
  if (--pendingLibraryReads === 0) steamReadOrder.clear();
}

useStore.subscribe((state, previous) => {
  const next = state.accounts?.steam;
  const before = previous.accounts?.steam;
  if (next === before) return;
  if (next?.revision != null && next.revision === before?.revision && next.connected === before?.connected) return;
  steamAchievementRevision++;
  // Replacing a login and losing connectivity are different events. Keep
  // offline progress for the same owner. A fresh library will repopulate
  // the next owner's summary, even if a previous scan was still in flight.
  if (!before && !previous.games.length) return;
  if (before?.revision != null && before.revision === next?.revision) return;
  steamReadOrder.clear();
  libraryScanVersion++;
  if (!state.games.length) return;
  if (state.games === previous.games) {
    const games = state.games.map(game => game.source === "steam" && game.achievements
      ? { ...game, achievements: null } : game);
    useStore.setState({ games });
  }
  void refreshLibrary().catch(() => {});
});

const set = useStore.setState;

/** Publish the new library and retire the previous association's media in the same update. */
export function replaceAssociatedGames(games: Game[], ids: readonly string[]) {
  set((state) => {
    if (!ids.length) return { games };
    const gameAssociationRevisions = { ...state.gameAssociationRevisions };
    for (const id of ids) gameAssociationRevisions[id] = (gameAssociationRevisions[id] ?? 0) + 1;
    return { games, gameAssociationRevisions };
  });
}

/** A library read which started before a correction may still contain the old game's artwork. */
function publishLibrary(games: Game[], previousRevisions: State["gameAssociationRevisions"], readOrder: number, loaded = false) {
  set((state) => {
    const revisions = state.gameAssociationRevisions;
    let updated = games;
    if (revisions !== previousRevisions) {
      const current = new Map(state.games.filter((game) => revisions[game.id] !== previousRevisions[game.id]).map((game) => [game.id, game]));
      updated = games.map((game) => {
        const replacement = current.get(game.id);
        current.delete(game.id);
        return replacement ?? game;
      }).concat([...current.values()]);
    }
    updated = keepUnchanged(state.games, updated, readOrder);
    publishedLibraryRead = readOrder;
    return loaded ? { games: updated, loaded: true } : { games: updated };
  });
}

/** A scan answers with new objects for every game. Those that didn't change keep the object
 *  the interface already holds, so only the covers that really changed are drawn again. */
function keepUnchanged(previous: Game[], next: Game[], readOrder: number): Game[] {
  if (!previous.length || previous === next) return next;
  const known = new Map(previous.map((game) => [game.id, game]));
  let same = previous.length === next.length;
  const kept = next.map((game, index) => {
    const before = known.get(game.id);
    // Keep an owner's progress when counters are missing or a personal read
    // arrived after this request started. A later scan can lower the count.
    if (game.source === "steam" && before?.achievements &&
        (!game.achievements || (steamReadOrder.get(game.id) ?? 0) >= readOrder)) {
      game = { ...game, achievements: before.achievements };
    }
    const unchanged = before && (before === game || JSON.stringify(before) === JSON.stringify(game)) ? before : game;
    if (unchanged !== previous[index]) same = false;
    return unchanged;
  });
  return same ? previous : kept;
}

let libraryScanVersion = 0;

async function refreshLibrary() {
  const scanVersion = libraryScanVersion;
  const revisions = useStore.getState().gameAssociationRevisions;
  const readOrder = ++libraryReadOrder;
  pendingLibraryReads++;
  try {
    const games = await api.getLibrary(false);
    if (scanVersion === libraryScanVersion && readOrder > publishedLibraryRead) publishLibrary(games, revisions, readOrder);
  } finally {
    finishLibraryRead();
  }
}
const get = useStore.getState;

/** Whether the library holds a console game: what makes the Emulation tab appear. */
export const hasEmulatedGames = (s: { games: Game[] }) => s.games.some((g) => !!g.emulationPlatform && !g.hidden);

/** Games, as opposed to the programs and sites on the Apps tab. */
export const isGame = (g: Game) => g.kind !== "app";

/** What's running, leaving out apps: Spotify being open says nothing about where the player is. */
export const gamesRunning = (s: { running: Running[]; games: Game[] }) => s.running.filter((r) => !s.games.some((g) => g.id === r.id && !isGame(g)));

// A launch reserves time before the first IPC. Keep the reservation until the
// last game exits, including when the player opens the Center or uses Alt+Tab.
useStore.subscribe((state, previous) => {
  if (state.running === previous.running && state.launching === previous.launching && state.games === previous.games) return;
  setGameBusy(state.launching?.phase === "starting" || gamesRunning(state).length > 0);
});

/** Whether the pad may drive Aster while it isn't focused: not while a game runs, nor while an
 *  app's window is in front of Aster. */
export const padIsFree = () => !gamesRunning(get()).length && !get().appInFront && !handedOff && !padElsewhere;

/** Any other program is in front of Aster's page, known to Aster or not: the pad is that program's. */
let padElsewhere = false;

/** A launch Aster stopped following («If the game opened, you're all set») may have left a game
 *  in front that Aster doesn't see: until Aster's own window has the focus again, the pad
 *  belongs to that game and must not move Aster behind it. */
let handedOff = false;
export const asterFocused = () => { handedOff = false; };

export const gameById = (id: string | null) =>
  id ? get().games.find((g) => g.id === id) ?? get().catalog.find((g) => g.id === id) ?? get().storeGames[id] ?? null : null;

export const isCatalog = (game: Game) => game.id.startsWith("gamepass:");
/** On a store's lists and not in the library: it opens in that store. */
export const isStoreItem = (game: Game) => !!game.tags?.includes("store");

/** The same game on Game Pass or in the library, which can install or play, for a store entry. */
export function ownCopy(game: Game): Game {
  const { games, catalog } = get();
  if (game.source === "steam") return games.find((g) => g.id === game.id) ?? game;
  const pass = catalog.find((c) => c.id === game.id.replace("msstore:", "gamepass:"));
  if (pass) return gamePassGames(games, [pass])[0];
  const family = game.sourceId?.toLowerCase();
  return (family && games.find((g) => g.source === "xbox" && g.sourceId.toLowerCase() === family)) || game;
}

/** The Game Pass catalog with library games standing in for their entries, so what's
 * installed plays instead of offering an install. Bundles and editions come without a
 * package name, so the title decides for them. */
export function gamePassGames(games: Game[], catalog: Game[]): Game[] {
  const partner = partnerLibrary(games);
  const byPackage = new Map<string, Game>();
  const byTitle = new Map<string, Game>();
  for (const g of games) {
    if (g.source !== "xbox") continue;
    const pfn = g.sourceId.toLowerCase();
    const title = baseTitle(g.name);
    if (!byPackage.has(pfn) || g.installed) byPackage.set(pfn, g);
    const named = byTitle.get(title);
    if (!named || (!named.installed && g.installed)) byTitle.set(title, g);
  }
  return catalog.map((c) => {
    const own = c.tags?.includes("external") ? partner(c) : (c.sourceId && byPackage.get(c.sourceId.toLowerCase())) || byTitle.get(baseTitle(c.name));
    // The library's copy, still filed under the catalog's collections and genres.
    if (!own) return c;
    // Its square cover too, when the library's copy has none of its own: square covers stay square here.
    const art = own.art.squareCover?.length || !c.art.squareCover?.length ? own.art : { ...own.art, squareCover: c.art.squareCover };
    return { ...own, art, tags: c.tags, genres: c.genres };
  });
}

function savedOwnership(): Record<string, XboxOwnership> {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem("aster.xboxOwnership") ?? "{}");
    if (!saved || typeof saved !== "object") return {};
    return Object.fromEntries(Object.entries(saved).filter(([, value]) => value === "owned" || value === "pass" || value === "none")) as Record<string, XboxOwnership>;
  } catch { return {}; }
}

/** Asks the Store which Xbox library games on Game Pass were bought, after the library or the catalog changes. */
export async function loadXboxOwnership() {
  if (!get().settings?.sources.xbox) return;
  try {
    const found = await api.xboxOwnership();
    const xboxOwned = { ...get().xboxOwned, ...found };
    set({ xboxOwned });
    try { localStorage.setItem("aster.xboxOwnership", JSON.stringify(xboxOwned)); } catch { /* kept for this run only */ }
  } catch (error) {
    api.log("warn", `xbox ownership: ${errorText(error)}`);
  }
}

let gamePassAsked = false;
/** Whether the Microsoft account has Game Pass, as the Store says: asked once a run with Xbox
 *  connected (and again from Settings). The setting follows the answer until the player sets it
 *  by hand; an unclear answer changes nothing. */
export async function checkGamePass(again = false): Promise<boolean | null> {
  const { settings, accounts } = get();
  if (!settings?.sources.xbox || !accounts?.xboxGamertag || (gamePassAsked && !again)) return null;
  gamePassAsked = true;
  const found = await api.gamePassSubscription().catch(() => null);
  let chosen = false;
  try { chosen = localStorage.getItem("aster.gamePassChosen") === "1"; } catch { /* nothing chosen */ }
  if (found !== null && !chosen && get().settings?.gamePass !== found) {
    await saveSettings({ gamePass: found });
    await loadCatalog();
  }
  return found;
}

/** The player set "I have a Game Pass subscription" themselves: the automatic check leaves it be. */
export function chooseGamePass(gamePass: boolean) {
  try { localStorage.setItem("aster.gamePassChosen", "1"); } catch { /* the check may follow the Store again */ }
  return saveSettings({ gamePass }).then(loadCatalog);
}

/** A Game Pass title the player hasn't bought: a catalog entry, or a library game the catalog
 *  lists that the Store doesn't say was bought. A bought game is an Xbox game, Game Pass or not. */
export function isPassTitle(game: Game) {
  if (!get().settings?.gamePass) return false;
  if (game.source !== "xbox") return gamePassPartner(game) === game.source;
  if (isCatalog(game)) return true;
  return onGamePass(game) && get().xboxOwned[game.id] !== "owned";
}

let passOf: [Game[], Game[]] | null = null;
let passIds = new Set<string>();
/** Whether a game is in the Game Pass catalog, in the library or not. */
export function onGamePass(game: Game) {
  const { games, catalog } = get();
  if (passOf?.[0] !== games || passOf?.[1] !== catalog) {
    passOf = [games, catalog];
    passIds = new Set(gamePassGames(games, catalog).map((g) => g.id));
  }
  return passIds.has(game.id);
}

export function publishGameArtwork(kind: ArtKind, result: SavedGameArtwork) {
  libraryScanVersion++;
  const ids = new Set(result.affectedIds);
  const old = new Set(result.previous);
  const picked = result.picked;
  const slot = kind === "square_cover" ? "squareCover" : kind;
  const update = (game: Game): Game => {
    if (!ids.has(game.id)) return game;
    const remaining = (game.art[slot] ?? []).filter((image) => image !== picked && !old.has(image));
    const images = picked === null ? remaining : [picked, ...remaining];
    return { ...game, art: { ...game.art, [slot]: images } };
  };
  set(s => ({
    games: result.games,
    catalog: s.catalog.map(update),
    xboxStore: s.xboxStore?.map(shelf => ({ ...shelf, games: shelf.games.map(update) })) ?? null,
    storeGames: { ...s.storeGames, ...Object.fromEntries(result.affectedIds.flatMap(id => {
      const current = s.storeGames[id];
      return current ? [[id, update(current)]] : [];
    })) },
  }));
  rememberInstalls();
}

function keepStoreGames(games: Game[]) {
  set((s) => ({ storeGames: { ...s.storeGames, ...Object.fromEntries(games.map((g) => [g.id, g])) } }));
}

let storeLanguage: string | null = null;

async function loadSteamStore() {
  if (!get().settings?.sources.steam) return set((st) => ({ steamStore: null, view: st.view === "steam" ? "home" : st.view }));
  if (storeLanguage === steamLanguage()) return;
  try {
    const home = await api.steamStoreHome();
    storeLanguage = steamLanguage();
    keepStoreGames(home.shelves.flatMap((s) => s.games));
    set({ steamStore: home });
  } catch (e) {
    api.log("warn", `steam store: ${e}`);
  }
}

/** A page of a Steam store list, all games if `tag` is null. */
export async function steamPage(list: string, tag: number | null, start: number) {
  const page = await api.steamStorePage(list, tag, start);
  keepStoreGames(page.games);
  return page;
}

let xboxStoreLanguage: string | null = null;

async function loadXboxStore() {
  if (!get().settings?.sources.xbox) return set({ xboxStore: null });
  if (xboxStoreLanguage === locale()) return;
  try {
    const shelves = await api.xboxStoreHome(locale().toLowerCase());
    xboxStoreLanguage = locale();
    keepStoreGames(shelves.flatMap((s) => s.games));
    set({ xboxStore: shelves });
  } catch (e) {
    api.log("warn", `xbox store: ${e}`);
  }
}

/** A page of a Microsoft Store list, counting from 1, all games if `genre` is null. */
export async function xboxPage(list: string, genre: string | null, page: number) {
  const found = await api.xboxStorePage(list, genre, page, locale().toLowerCase());
  keepStoreGames(found.games);
  return found;
}

/** The stores' games by name, for search. Each store answers for itself: one being down hides only its own. */
export async function searchStores(query: string): Promise<Game[]> {
  const sources = get().settings?.sources;
  const [xbox, steam] = await Promise.all([
    sources?.xbox ? api.xboxStoreSearch(query, locale().toLowerCase()).catch(() => []) : [],
    sources?.steam ? api.steamStoreSearch(query).catch(() => []) : [],
  ]);
  const games = [
    ...xbox.map(({ game, price, was, currency }) => ({
      ...game,
      price: price === null ? null : money(price, currency),
      discount: price !== null && was && was > price ? Math.round((1 - price / was) * 100) : null,
    })),
    ...steam,
  ];
  keepStoreGames(games);
  return games;
}

/** Installs the game behind an edition: the library's copy of it if there is one, and its own entry if not. */
export function installEdition(from: Game, found: Editions) {
  const listing = get().catalog.find(c => c.tags?.includes("external") && (c.id === "gamepass:" + found.game || (found.pfn && c.sourceId.toLowerCase() === found.pfn.toLowerCase())));
  if (listing) {
    const [target] = gamePassGames(get().games, [listing]);
    set({ detailsId: target.id, installAsk: null });
    if (!target.installed) void launchSelected(target);
    return;
  }
  const family = found.pfn.toLowerCase();
  const copy = family ? get().games.find((g) => g.source === "xbox" && g.sourceId.toLowerCase() === family) : undefined;
  const target = copy ?? { ...from, id: `msstore:${found.game}`, name: found.title, sourceId: found.pfn };
  if (!copy) keepStoreGames([target]);
  set({ detailsId: target.id, installAsk: target.installed ? null : { id: target.id, packages: [found.game], anyway: true } });
}

/** Settings, with this store's sign-in open. */
export function openSignIn(store: "steam" | "xbox") {
  set({ view: "settings", detailsId: null, signInAsk: store });
}

export async function loadCatalog() {
  const s = get().settings;
  if (!s?.sources.xbox || !s.gamePass) {
    set({ catalog: [] });
    // Without a subscription the Store still says which Xbox games were bought, and only those
    // stay in the Xbox collection.
    if (s?.sources.xbox) void loadXboxOwnership();
    return;
  }
  try {
    set({ catalog: await api.gamepassCatalog(locale().toLowerCase()) });
    void loadXboxOwnership();
  } catch (e) {
    api.log("warn", `game pass catalog: ${e}`);
  }
}

const INSTALLING_KEY = "aster.installing";
const INSTALLING_STORE_KEY = "aster.installingStore";
const INSTALL_STARTS_KEY = "aster.installingSince";
const installStarts = new Map<string, number>();
try {
  const saved: unknown = JSON.parse(localStorage.getItem(INSTALL_STARTS_KEY) ?? "{}");
  if (saved && typeof saved === "object") {
    for (const [id, time] of Object.entries(saved)) {
      if (typeof time === "number" && Number.isFinite(time) && time > 0) installStarts.set(id, time);
    }
  }
} catch { /* Tracking continues in memory if storage is unavailable. */ }

async function recordInstalled(game: Game, installedAt: number) {
  if (!game.installed || !isGame(game)) return;
  if (isTauri) {
    try { await (await import("./asterApi")).invoke("record_game_install", { id: game.id, installedAt }); }
    catch (error) { api.log("warn", `Could not save install time: ${errorText(error)}`); return; }
  }
  set(s => ({ games: s.games.map(g => g.id === game.id
    ? { ...g, installedAt: Math.max(g.installedAt ?? 0, installedAt) } : g) }));
}

/** Installs on their way, kept across runs: Windows carries on after Aster closes. A store entry
 *  is kept whole, as nothing else lists it on the next run. */
function rememberInstalls() {
  try {
    const installs = get().installs;
    const ids = Object.keys(installs).filter(id => installs[id].state !== "done");
    localStorage.setItem(INSTALLING_KEY, JSON.stringify(ids));
    localStorage.setItem(INSTALL_STARTS_KEY, JSON.stringify(Object.fromEntries(installStarts)));
    localStorage.setItem(INSTALLING_STORE_KEY, JSON.stringify(ids.map((id) => get().storeGames[id]).filter((g) => g?.id.startsWith("msstore:"))));
  } catch {
    // Without storage the only loss is the notice in followInstalls.
  }
}

function rememberedInstalls(): string[] {
  try {
    return JSON.parse(localStorage.getItem(INSTALLING_KEY) ?? "[]");
  } catch {
    return [];
  }
}

function rememberedStoreGames(): Game[] {
  try {
    return JSON.parse(localStorage.getItem(INSTALLING_STORE_KEY) ?? "[]");
  } catch {
    return [];
  }
}

let followed = false;
/**
 * Catches up once on what Windows did on its own: installs still going, from before a restart or
 * from the Store, and those that finished while Aster was closed. Runs after a scan, so a
 * finished game is in the library by now.
 */
async function followInstalls() {
  if (followed) return;
  followed = true;
  const before = rememberedInstalls();
  const fromStores = rememberedStoreGames();
  keepStoreGames(fromStores);
  const products = await api.installsUnderWay().catch(() => [] as string[]);
  const { games, catalog } = get();
  for (const game of gamePassGames(games, catalog)) {
    if (isCatalog(game) && products.includes(game.id.replace("gamepass:", ""))) startInstall(game, true);
  }
  for (const game of games) {
    if (products.includes(game.id)) {
      if (game.installed && game.source === "steam") void api.installGame(game.id).catch(() => {});
      else if (!game.installed) void startInstall(game, true);
    } else if (before.includes(game.id) && !game.managedInstall && !game.installed && externalInstall(game.source)) {
      await resumeExternalInstall(game.id).catch(() => {});
    }
  }
  for (const game of fromStores) {
    if (products.includes(game.id)) startInstall(game, true, [game.id.replace("msstore:", "")]);
  }
  for (const id of before) {
    const listed = catalog.find((g) => g.id === id);
    const fromStore = fromStores.find((g) => g.id === id);
    if (products.includes(id) || products.includes(id.replace(/^gamepass:/, ""))) continue;
    const own = listed ? gamePassGames(games, [listed])[0] : fromStore ? ownCopy(fromStore) : games.find((g) => g.id === id);
    if (!own || isCatalog(own) || !own.installed) continue;
    const started = installStarts.get(id);
    // A legacy pending id can also be a client update. Only a tracked fresh install has a start.
    if (!started) continue;
    if (!own.installedAt || own.installedAt < started) await recordInstalled(own, started);
    installStarts.delete(id);
    gameDownloadNotice(own, "Download complete");
  }
  rememberInstalls();
}

export async function removeAppFromAster(app: Game): Promise<boolean> {
  try {
    publishLibraryRemoval(await api.removeApp(app.id), [app.id]);
    toast({ key: "Removed {name} from Apps", vars: { name: app.name } }, "good");
    return true;
  } catch (error) {
    toast(errorText(error), "warn");
    return false;
  }
}

export async function removeCustomGameFromAster(id: string) {
  publishLibraryRemoval(await api.removeCustomGame(id), [id]);
}

function publishLibraryRemoval(games: Game[], ids: string[]) {
  libraryScanVersion++;
  for (const batch of settingsBatches) {
    const old = batch.settings.aster?.gameMedia;
    if (!old || !ids.some((id) => id in old)) continue;
    const gameMedia = { ...old };
    for (const id of ids) delete gameMedia[id];
    batch.settings = { ...batch.settings, aster: { ...batch.settings.aster, gameMedia } };
  }
  set(({ settings }) => {
    const gameMedia = { ...settings?.aster?.gameMedia };
    for (const id of ids) delete gameMedia[id];
    return { games, ...(settings?.aster?.gameMedia ? { settings: { ...settings, aster: { ...settings.aster, gameMedia } } } : {}) };
  });
}

// Only retain bounded square candidates. The actual proportions are checked by Img after decoding.
function noticeSquares(sources?: string[]) {
  return Array.isArray(sources) ? sources.filter(s => typeof s === "string" && s.length > 0 && s.length <= 2048 && !/^data:/i.test(s)).slice(0, 4) : [];
}

// Take the snapshot before an uninstall removes the entry. A Game Pass item may borrow
// square art from its installed copy without changing the destination of the notice.
export function gameNoticeMedia(game: Pick<Game, "id"> & Partial<Pick<Game, "art">>, gameId = game.id) {
  const listed = gameById(game.id);
  const own = listed && isCatalog(listed) ? gamePassGames(get().games, [listed])[0] : listed;
  const squareCovers = [...new Set([...noticeSquares(game.art?.squareCover), ...noticeSquares(own?.art.squareCover),
    ...noticeSquares(listed?.art.squareCover), ...noticeSquares(gameId !== game.id ? gameById(gameId)?.art.squareCover : undefined)])].slice(0, 4);
  return squareCovers.length ? { gameId, squareCovers } : { gameId };
}

// A saved notice can predate snapshots, or the library can arrive after the history.
export function useNoticeCovers(notice: Notice) {
  const gameId = notice.category === "installs" ? notice.media?.gameId : undefined;
  const live = useStore(() => gameId ? gameById(gameId)?.art.squareCover : undefined);
  const archived = noticeSquares(notice.media?.squareCovers);
  if (notice.category !== "installs") return notice.media?.icon ? [] : archived;
  return [...new Set([...archived, ...noticeSquares(live)])];
}

export function gameDownloadNotice(game: Pick<Game, "id" | "name"> & Partial<Pick<Game, "art">>,
  key: "Download complete" | "Update complete" | "Texture Pack installed" | "DLC installed") {
  notify({ key }, "good", "installs", false, { ...gameNoticeMedia(game), detail: game.name });
}

export function toast(text: string | NoticeMessage, tone: NotificationTone = "info", category: NotificationCategory = "system", gameId?: string) {
  const media = category === "installs" && gameId ? gameNoticeMedia({ id: gameId }) : gameId ? { gameId } : undefined;
  notify(text, tone, category, false, media);
}

let focusTimer = 0;
/** Background art and accent follow focus, debounced so fast scrolling doesn't strobe. */
/** What the tab in view has selected now, for actions on "this game" such as closing it. */
export function setSelected(id: string | null) {
  if (get().selectedId !== id) set({ selectedId: id });
}

/** `immediate` skips the short wait that lets a quick run of moves settle: for a tab coming back into view. */
export function setFocus(game: Game | null, immediate = false) {
  if (!game) return;
  // Back on the game the art already shows, before the move away from it landed: that move is off,
  // or the art and trailer would stay on the other game while this one is selected.
  clearTimeout(focusTimer);
  if (get().focusId === game.id) return;
  const apply = async () => {
    set({ focusId: game.id });
    // Andrea, 10 Dec: the accent follows the game in focus in the Library, Emulation and own tabs too, not only in the Home.
    const view = get().view;
    // Andrea, 11 Dec: and in «For you», where the automatic colour stayed the same whatever game was chosen.
    if (!(view === "home" || view === "library" || view === "emulation" || view === "tonight" || view.startsWith("custom:")) && get().detailsId === null) return;
    const accent = await accentFor(game);
    if (get().focusId === game.id) set({ accent });
  };
  if (immediate) void apply();
  // Andrea, 22 Dec: «quando si visualizzano degli oggetti nella libreria, metti un cambio di LED sul controller
  // e sull'interfaccia di accento di 0,05 secondi» (it was half a second since 21 Dec).
  else focusTimer = window.setTimeout(apply, ["library", "emulation"].includes(get().view) ? 50 : 90);
}

function syncInterfaceSounds(settings: Settings) {
  setSoundVolume(settings.aster?.interfaceSoundsVolume ?? DEFAULT_SOUND_VOLUME);
  setSoundEnabled(settings.sounds);
}

let startup: Promise<void> | undefined;
export function boot() {
  return startup ??= initialize().catch((error) => { startup = undefined; throw error; });
}

async function initialize() {
  const [settings, cached, running, accounts] = await Promise.all([
    measureStartup("settings", () => api.getSettings()),
    measureStartup("cached-library", () => api.getLibrary(false)),
    measureStartup("running-games", () => api.runningGames()),
    measureStartup("accounts", () => api.accountsStatus()).catch(() => null),
  ]);
  syncInterfaceSounds(settings);
  // A language loaded on demand is ready before the first screen shows in it.
  await loadLanguage(settings.language).catch(() => undefined);
  set({ settings, games: cached, running, accounts });
  // The library saved by the last session is enough to open Home: the online rescan carries on behind it.
  if (cached.some((game) => !game.hidden && isGame(game))) set({ loaded: true });
  const language = resolveLanguageId(settings.language);
  if (language !== settings.language) {
    void saveSettings({ language }).catch(() => api.log("warn", "Could not save the explicit interface language"));
  }
  startupMark("initial-state-ready");
  // Xbox mode opened Aster again while an update installs, and the installer is about to close
  // this copy, or to finish. Wait on the update screen instead of starting up a version that's
  // on its way out: no scan, no setup, no update check.
  const installing = await measureStartup("update-check", () => api.updateInProgress()).catch(() => null);
  if (installing) {
    startupMark("update-waiting");
    api.log("info", `update ${installing} is installing: waiting for it`);
    set({ updating: { version: installing, downloaded: 0, total: null, restartIn: 0 } });
    while (await api.updateInProgress().catch(() => null)) await new Promise((r) => setTimeout(r, 1000));
    startupMark("update-complete");
    set({ updating: null });
  }
  void api.installs().then(restoreInstallSnapshot, () => restoreInstallSnapshot([]));
  api.appVersion().then((version) => set({ version }));
  // The library scan carries on behind it, so setup can show what it found.
  if (!setupDone()) set({ setupStep: 0 });
  // Development only: ?setup=2 opens setup at that step, for screenshots and design work.
  const devStep = import.meta.env.DEV ? new URLSearchParams(location.search).get("setup") : null;
  if (devStep !== null) set({ setupStep: Math.max(0, Math.min(17, Number(devStep) || 0)) });
  await measureStartup("library-enrichment", () => rescan(true));
  void startupEmulationUpdate();
  // Andrea, 17 Dec: a newer Aster on GitHub is announced once, with a notice that opens Settings → Aster updates.
  if (isTauri || new URLSearchParams(location.search).has("asterUpdate")) setTimeout(() => void announceAsterUpdate().then((release) => {
    if (!release) return;
    // Not over the first setup or a game: the popup waits for a start where it can be answered.
    const state = useStore.getState();
    if (state.setupStep !== null || gamesRunning(state).length > 0) return;
    if (firstSightOfUpdate(release.version)) openAsterUpdates();
  }), 6_000);
  // A dev build would "update" itself into the installed release, unless it was built to take a
  // test feed (tools/ally.sh build-dev update-test). Sample data offers one with ?mockUpdate.
  if (updatesHere()) {
    setTimeout(checkForUpdate, 4_000);
    setInterval(checkForUpdate, 6 * 3600_000);
  }
}

export const updatesHere = () => !isTauri && new URLSearchParams(location.search).has("mockUpdate");

const SETUP_KEY = "aster.setupDone";

/** Whether setup ran on this PC; true when storage is unavailable, so it can't come back every start. */
export function setupDone(): boolean {
  try {
    return !!localStorage.getItem(SETUP_KEY);
  } catch {
    return true;
  }
}

/** First-run setup, from the start: Settings offers it again. */
export function openSetup() {
  set({ setupStep: 0, overlay: null, detailsId: null });
}

export function closeSetup() {
  set({
    setupStep: null,
    view: "home",
    overlay: null,
    detailsId: null,
    detailsBackToSearch: false,
    resumeSearch: false,
    mediaFromHome: false,
    mediaFolderId: null,
    signInAsk: null,
    gameMenu: null,
    cancelAsk: null,
    accountAsk: null,
    installAsk: null,
    focusId: null,
    selectedId: null,
  });
  try {
    localStorage.setItem(SETUP_KEY, "1");
  } catch {
    // It shows again next time, which beats not showing at all.
  }
}

const SNOOZE_KEY = "aster.updateLater";
const SNOOZE = 24 * 3600_000;

/** Offers a new version, unless "Later" was chosen less than a day ago. The banner then waits
 *  until setup and any game are out of the way; Settings shows the update either way. */
async function checkForUpdate() {
  if (backgroundUpdatePending) return;
  backgroundUpdatePending = true;
  try {
    // Let any simultaneous launch update the store before polling.
    do { await waitForGameIdle(); } while (gameBusy());
    if (get().updating || get().checkingUpdate || get().updateOffer) return;
    await checkBackgroundVersion();
  } finally { backgroundUpdatePending = false; }
}

let backgroundUpdatePending = false;

async function checkBackgroundVersion() {
  const version = await api.checkUpdate().catch((e) => {
    api.log("warn", `update check: ${e}`);
    return null;
  });
  if (!version) return;
  set({ update: version });
  if (!snoozed()) set({ updateOffer: version });
}

function snoozed(): boolean {
  try {
    return Date.now() - Number(localStorage.getItem(SNOOZE_KEY) ?? 0) < SNOOZE;
  } catch {
    return false;
  }
}

/** "Later": no offer for a day, whatever version comes out meanwhile. */
export function dismissUpdateOffer() {
  set({ updateOffer: null });
  try {
    localStorage.setItem(SNOOZE_KEY, String(Date.now()));
  } catch {
    // Then it asks again next start, which is still only once a run.
  }
}

/** The Settings button: unlike the background check, it always says how it went. */
export async function checkForUpdateNow() {
  if (!updatesHere() || get().checkingUpdate) return;
  set({ checkingUpdate: true });
  try {
    const version = await api.checkUpdate();
    if (!version) toast(t("You're on the latest version"), "good");
    else {
      // Settings' own row turns into the update, right where the player is looking.
      set({ update: version });
      toast(t("Aster {version} is out", { version }), "good");
    }
  } catch (e) {
    api.log("warn", `update check: ${e}`);
    toast({ key: "Couldn't check for updates" }, "warn");
  } finally {
    set({ checkingUpdate: false });
  }
}

export async function installUpdate() {
  if (gamesRunning(get()).length) return toast(t("Close the game first, then update"), "warn");
  const version = get().update ?? "";
  set({ updateOffer: null, updating: { version, downloaded: 0, total: null, restartIn: null } });
  const patch = (p: Partial<Updating>) => set((s) => ({ updating: s.updating && { ...s.updating, ...p } }));
  try {
    await api.installUpdate(
      (downloaded, total) => patch({ downloaded, total }),
      // A few seconds' warning: the window is about to close, and it isn't a crash.
      async () => {
        for (let n = 3; n > 0; n--) {
          patch({ restartIn: n });
          await new Promise((r) => setTimeout(r, 1000));
        }
        patch({ restartIn: 0 });
        // The copy Xbox mode opens while the installer works sees this and waits.
        await api.beginUpdate(version).catch(() => {});
      },
    );
    // On Windows the installer has closed Aster by now; sample data has nothing to restart into.
    if (!isTauri) setTimeout(() => set({ updating: null }), 1500);
  } catch (e) {
    api.log("warn", `update: ${e}`);
    // Copies Xbox mode opens from now on start up as usual.
    api.endUpdate().catch(() => {});
    set({ updating: null });
    toast(t("Update failed: {error}", { error: errorText(e) }), "warn");
  }
}

let queuedInstalledRefresh: Promise<void> | undefined;

export function refreshInstalledLibrary(): Promise<void> {
  if (!get().scanning) return rescan(false, true);
  // The current scan may have sampled the disk before the player requested a refresh.
  return queuedInstalledRefresh ??= new Promise<void>((resolve) => {
    const unsubscribe = useStore.subscribe(({ scanning }) => {
      if (scanning) return;
      unsubscribe();
      resolve();
    });
  }).then(() => {
    queuedInstalledRefresh = undefined;
    return refreshInstalledLibrary();
  });
}

let emulationRefresh: Promise<void> | undefined;

type EmulationRefreshOptions = { platforms?: string[]; prune?: boolean; quiet?: boolean };

export function refreshEmulatedLibrary(options: EmulationRefreshOptions = {}): Promise<void> {
  if (get().settings?.aster?.emulation?.libraryRemoved) return Promise.resolve();
  if (emulationRefresh) return emulationRefresh;
  emulationRefresh = runEmulationRefresh(options).finally(() => { emulationRefresh = undefined; });
  return emulationRefresh;
}

/** The consoles the player has set up: one row each under «Automatic ROM folder updates» (Andrea, E20). */
export function configuredEmulationPlatforms(settings: Settings | null | undefined, games: Game[] = []): string[] {
  const profiles = settings?.aster?.emulatorProfiles ?? [];
  const found = new Set(profiles.map((profile) => profile.platform).filter((platform): platform is string => !!platform));
  for (const game of games) if (game.emulationPlatform && game.sourceId.startsWith("emu-")) found.add(game.emulationPlatform);
  return [...found];
}

/** Andrea, 18 Dec: «sono stati rilevati nuovi giochi per gameboy… Eh certo li avevo esclusi alcuni nell'importazione!»
 *  Games marked «Do not import» during a review are not new games: only the others count for an offer. */
export function offeredRomCount(entry: { count: number; paths?: readonly string[] }, excluded: readonly string[] = []) {
  if (!excluded.length || !entry.paths?.length) return entry.count;
  const skipped = new Set(excluded.map((path) => path.replaceAll("/", "\\").replace(/[\\]+$/, "").toLowerCase()));
  return entry.count - entry.paths.filter((path) => skipped.has(path.replaceAll("/", "\\").replace(/[\\]+$/, "").toLowerCase())).length;
}

/** Andrea (E20): at every start, the ROM folders of the consoles switched on are checked, and new or
 *  deleted games enter or leave the library; with «Scan automatically for new consoles» on, a console
 *  with games but no emulator yet is offered for setup. */
async function startupEmulationUpdate() {
  if (!isTauri) return;
  while (gameBusy()) await waitForGameIdle();
  const { settings, games } = get();
  const emulation = settings?.aster?.emulation;
  if (!emulation || emulation.libraryRemoved || !settings?.aster?.emulatorProfiles?.length) return;
  const platforms = configuredEmulationPlatforms(settings, games).filter((platform) => emulation.autoRescan?.[platform] !== false);
  if (platforms.length) await refreshEmulatedLibrary({ platforms, prune: true, quiet: true });
  const checked = new Set<string>();
  for (;;) {
    // The player can remove a library, dismiss an offer or connect a different
    // drive while a game runs. Never scan a root from the old snapshot.
    while (gameBusy()) await waitForGameIdle();
    const prefs = get().settings?.aster;
    const current = prefs?.emulation;
    if (!prefs?.emulatorProfiles?.length || !current || current.libraryRemoved || current.autoDetectConsoles === false) {
      if (current?.autoDetectConsoles === false) api.log("info", "emulation: new console search is off in Settings");
      return;
    }
    const root = current.roots?.find((folder) => !checked.has(folder));
    if (!root) {
      api.log("info", `emulation: new console search done, ${checked.size} ROM folders read, nothing to offer`);
      return;
    }
    checked.add(root);
    const found = await invoke<{ romPlatforms?: { platform: string; folder: string; count: number; paths?: string[] }[] }>("emulator_discover", { root })
      .catch((error) => { api.log("warn", `emulation: new console search could not read ROM folder ${checked.size}: ${errorText(error)}`); return null; });
    if (!found?.romPlatforms?.length) continue;
    while (gameBusy()) await waitForGameIdle();
    const latest = get();
    const options = latest.settings?.aster?.emulation;
    if (!latest.settings?.aster?.emulatorProfiles?.length || !options?.roots?.includes(root)
        || options.libraryRemoved || options.autoDetectConsoles === false) continue;
    const configured = configuredEmulationPlatforms(latest.settings, latest.games);
    const offer = found.romPlatforms.find((entry) => !configured.includes(entry.platform)
      && !options.dismissedConsoles?.includes(entry.platform) && offeredRomCount(entry, options.excluded) > 0);
    // What was found and why each console is or is not offered: a player's report says it all.
    api.log("info", `emulation: new console search, ROM folder ${checked.size}: ` + found.romPlatforms.map((entry) => `${entry.platform}=${entry.count}` +
      (configured.includes(entry.platform) ? " (set up)" : options.dismissedConsoles?.includes(entry.platform) ? " (answered «Not now»)"
        : offeredRomCount(entry, options.excluded) <= 0 ? " (all left out)" : " (new)")).join(", ") + (offer ? `; offering ${offer.platform}` : ""));
    if (offer) { set({ consoleOffer: { platform: offer.platform, folder: offer.folder, count: offer.count, paths: offer.paths } }); return; }
  }
}

export async function removeEmulatedLibrary() {
  try {
    const result = await invoke<{ removedIds: string[]; settings: Settings }>("remove_emulation_library");
    const removed = new Set(result.removedIds);
    libraryScanVersion++;
    set((state) => ({
      games: state.games.filter(({ id }) => !removed.has(id)),
      settings: state.settings ? { ...state.settings, aster: { ...state.settings.aster,
        emulation: result.settings.aster?.emulation, gameMedia: result.settings.aster?.gameMedia } } : result.settings,
    }));
    toast(t("Emulation library removed"), "good");
  } catch (error) {
    toast(errorText(error), "warn");
  }
}

async function runEmulationRefresh({ platforms, prune, quiet }: EmulationRefreshOptions = {}) {
  const scanId = crypto.randomUUID();
  const job = trackActivityTransfer({ id: "cache:emulation-library", kind: "cache", state: "running",
    title: t("Refresh emulation library"), icon: "rescan", open: () => openAsterSettings("emulation", "emulation-library-refresh") });
  let remove: (() => void) | undefined;
  try {
    remove = await listen<EmulationScanProgress>("aster:rom-scan-progress", ({ payload }) => {
      if (payload.scanId !== scanId) return;
      if (payload.artwork) job.update({ state: "processing", progress: activityProgress(payload.artwork.done, payload.artwork.total, "items") });
      else if (payload.phase === "metadata") job.update({ state: "processing" });
    }, { target: "main" });
    // Registration is asynchronous. A game can start or a console can be
    // removed between starting the automatic refresh and dispatching it.
    if (quiet) {
      while (gameBusy()) await waitForGameIdle();
      const { settings, games } = get();
      const options = settings?.aster?.emulation;
      if (!options || options.libraryRemoved || !settings?.aster?.emulatorProfiles?.length) return;
      const configured = new Set(configuredEmulationPlatforms(settings, games));
      platforms = platforms?.filter(platform => configured.has(platform) && options.autoRescan?.[platform] !== false);
      if (!platforms?.length) return;
    }
    const result = await invoke<{ added: number; partial: boolean; removed?: number }>("refresh_emulation_library", { scanId, platforms, prune });
    if (result.added > 0 || result.removed || !quiet) await refreshLibrary();
    // At startup the update speaks only when something changed (Andrea, E20).
    if (result.partial && !quiet) toast(t("Some emulation folders could not be fully refreshed."), "warn");
    if (result.added > 0) toast(result.added === 1 ? t("1 new game found") : t("{n} new games found", { n: result.added }), "good");
    else if (!result.partial && !quiet && !result.removed) toast(t("No new emulated games found."), "good");
    if (result.removed) toast(result.removed === 1 ? t("1 game left the library: its file is gone")
      : t("{n} games left the library: their files are gone", { n: result.removed }), "info");
  } catch (error) {
    if (quiet) api.log("warn", `emulation: startup ROM folder update failed: ${errorText(error)}`);
    else toast(t("Scan failed: {error}", { error: errorText(error) }), "warn");
  } finally {
    remove?.();
    job.finish();
  }
}

function libraryIdentity(game: Game) {
  const sourceId = game.sourceId.trim().toLowerCase();
  return {
    id: game.id,
    title: `${game.source}:${game.name.trim().toLowerCase()}`,
    product: sourceId ? `${game.source}:${sourceId}` : "",
    bare: baseTitle(game.name),
  };
}

type LibraryIdentity = ReturnType<typeof libraryIdentity>;
// Store catalogs can temporarily omit a title more than once after uninstalling it.
const uninstalledGames = new Map<string, LibraryIdentity>();

function libraryIdentityLookup(known: LibraryIdentity[]) {
  const ids = new Set<string>();
  const products = new Set<string>();
  const titles = new Map<string, boolean>();
  for (const { id, title, product } of known) {
    ids.add(id);
    if (product) products.add(product);
    titles.set(title, Boolean(titles.get(title)) || !product);
  }
  return (game: Game) => {
    const { id, title, product } = libraryIdentity(game);
    return ids.has(id) || (product ? products.has(product) || titles.get(title) === true : titles.has(title));
  };
}

let firstScanPending = true;
export async function rescan(quiet = false, localOnly = false, onLibraryReady?: () => void) {
  if (get().scanning) return;
  set({ scanning: true });
  pendingLibraryReads++;
  try {
    // Apps on the Apps tab aren't games: they don't count as new games found.
    const shown = (list: Game[]) => list.filter((g) => !g.hidden && isGame(g)).length;
    const before = shown(get().games);
    // A game is new only if it wasn't in the library in any form: one just uninstalled comes back as
    // "to download" (often under another id), and that is not a new game.
    const previous = get().games;
    const firstScan = firstScanPending;
    firstScanPending = false;
    const revisions = get().gameAssociationRevisions;
    let readOrder = ++libraryReadOrder;
    let scanVersion = libraryScanVersion;
    const read = () => api.getLibrary(true, localOnly || undefined);
    let scanned = await (firstScan ? measureStartup("library-scan", read) : read());
    // Each replacement request can itself span another account change.
    while (scanVersion !== libraryScanVersion || readOrder < publishedLibraryRead) {
      scanVersion = libraryScanVersion;
      readOrder = ++libraryReadOrder;
      scanned = await api.getLibrary(false);
    }
    // The first authoritative scan decides whether Home really is empty. Artwork
    // and catalog enrichment can continue after the playable library is ready.
    libraryScanVersion += 1;
    publishLibrary(scanned, revisions, readOrder, true);
    onLibraryReady?.();
    const games = get().games;
    const known = libraryIdentityLookup([...previous.map(libraryIdentity), ...uninstalledGames.values()]);
    // Andrea, 24 Dec (The Saboteur, EA): «1 new game found» after an uninstall. The game came back to download
    // under another store's entry, so its title alone says it is the one just removed.
    const removedTitles = new Set([...uninstalledGames.values()].map(game => game.bare));
    const added = games.filter(game => !game.hidden && isGame(game) && !known(game) && !removedTitles.has(baseTitle(game.name))).length;
    if (firstScan) startupMark("library-ready");
    const count = games.filter(isGame).length;
    if (!quiet) toast(count === 1 ? t("Library updated: 1 game") : t("Library updated: {n} games", { n: count }), "good");
    // Games that finished installing with Aster closed get a notice of their own in followInstalls.
    else if (added > 0 && before > 0 && (followed || !rememberedInstalls().length)) toast({ key: added === 1 ? "1 new game found" : "{n} new games found", vars: { n: added } }, "good");
    if (localOnly) return;
    if (await api.resolveArt()) await refreshLibrary();
    if (await api.measureSizes()) await refreshLibrary();
    // Games from other stores that matched a Steam page get its art too, Steam turned on or not.
    if (get().games.some((g) => g.steamAppId) && (await api.resolveSteamFacts().catch(() => false))) await refreshLibrary();
    const previousAccounts = get().accounts;
    const accounts = await api.accountsStatus();
    if (get().accounts === previousAccounts) set({ accounts });
    await loadCatalog();
    void checkGamePass();
    void followInstalls();
    void loadSteamStore();
    void loadXboxStore();
  } catch (e) {
    if (!get().loaded && get().settings && !get().games.length && get().setupStep === null) throw e;
    if (get().settings) set({ loaded: true });
    toast(t("Scan failed: {error}", { error: errorText(e) }), "warn");
  } finally {
    finishLibraryRead();
    set({ scanning: false });
  }
}

let settingsSave = Promise.resolve<void>(undefined);
let pendingThemeRemoval: Promise<MediaRemoval> | undefined;
type SettingsBatch = { settings: Settings; persist: Promise<void>; flush: () => void };
const settingsBatches = new Set<SettingsBatch>();
let pendingSettingsSave: SettingsBatch | undefined;
let pendingSettingsWork = 0;

export function hasPendingSettings() {
  return pendingSettingsWork > 0;
}

export async function flushSettings() {
  while (pendingSettingsWork > 0) {
    const current = settingsSave;
    pendingSettingsSave?.flush();
    await current;
  }
}

function withoutRemovedThemes(settings: Settings, result: MediaRemoval): Settings {
  const aster = settings.aster;
  const current = aster?.gameMedia;
  if (!current) return settings;
  const gameMedia = withoutRemovedGameMedia(current, result);
  return gameMedia === current ? settings : { ...settings, aster: { ...aster, gameMedia } };
}

/** Runs a removal of downloaded themes or soundbites between settings saves, then drops what it cleared. */
export function persistGameThemeRemoval<T extends MediaRemoval>(remove: () => Promise<T>) {
  pendingSettingsWork++;
  const work = settingsSave.catch(() => {}).then(async () => {
    const result = await remove();
    set(({ settings }) => settings ? { settings: withoutRemovedThemes(settings, result) } : {});
    return result;
  });
  pendingThemeRemoval = work;
  settingsSave = work.then(() => {}, () => {});
  void settingsSave.then(() => {
    pendingSettingsWork--;
    if (pendingThemeRemoval === work) pendingThemeRemoval = undefined;
  });
  return work;
}

export async function restoreSavedPreferences(restore: () => Promise<void>) {
  await settingsSave.catch(() => {});
  await restore();
  const settings = await api.getSettings();
  set({ settings });
  syncInterfaceSounds(settings);
  void refreshLibrary().catch(() => {});
}

// Serialize a commit that must update the interface only after the settings are saved.
export function commitSettings(update: (settings: Settings) => Settings) {
  pendingSettingsSave?.flush();
  pendingSettingsWork++;
  const work = settingsSave.catch(() => {}).then(async () => {
    const current = await api.getSettings();
    await api.saveSettings(update(current));
    for (const batch of settingsBatches) batch.settings = update(batch.settings);
    set(({ settings }) => settings ? { settings: update(settings) } : {});
  });
  settingsSave = work.then(() => {}, () => {});
  void settingsSave.then(() => { pendingSettingsWork--; });
  return work;
}

export async function saveSettings(patch: Partial<Settings>) {
  const keyChanged = patch.steamgriddbKey !== undefined && patch.steamgriddbKey !== get().settings?.steamgriddbKey;
  const settings = { ...get().settings!, ...patch };
  set({ settings });
  syncInterfaceSounds(settings);
  if (pendingSettingsSave?.persist === settingsSave) {
    pendingSettingsSave.settings = settings;
  } else {
    const removal = pendingThemeRemoval;
    let flush = () => {};
    const ready = new Promise<void>(resolve => {
      const timer = setTimeout(resolve, 150);
      flush = () => { clearTimeout(timer); resolve(); };
    });
    const batch = { settings, persist: Promise.resolve(), flush };
    settingsBatches.add(batch);
    pendingSettingsWork++;
    batch.persist = settingsSave.catch(() => {}).then(async () => {
      // UI feedback is immediate. Nearby slider changes share one disk write.
      await ready;
      if (pendingSettingsSave === batch) pendingSettingsSave = undefined;
      const removed = await removal?.catch(() => undefined);
      await api.saveSettings(removed ? withoutRemovedThemes(batch.settings, removed) : batch.settings);
    });
    pendingSettingsSave = batch;
    settingsSave = batch.persist;
    const settled = () => { settingsBatches.delete(batch); pendingSettingsWork--; };
    void batch.persist.then(settled, settled);
  }
  await settingsSave;
  // Saving a new key drops the art found before it, so look it up again right away.
  // Not waited for: the key screen stayed blocked until every cover was looked up again, and a failed
  // lookup was reported as a key that hadn't been saved.
  if (keyChanged) void api.resolveArt().then((changed) => changed ? refreshLibrary() : undefined).catch(() => {});
}

function patchGame(id: string, patch: Partial<Game>) {
  set((s) => ({ games: s.games.map((g) => (g.id === id ? { ...g, ...patch } : g)) }));
}

export async function toggleFavorite(game: Game) {
  const value = !game.favorite;
  patchGame(game.id, { favorite: value });
  try { await api.setFlag(game.id, "favorite", value); }
  catch (error) {
    if (get().games.find((entry) => entry.id === game.id)?.favorite === value) patchGame(game.id, { favorite: !value });
    toast(errorText(error), "warn");
    return;
  }
  toast({ key: value ? "Added {name} to favorites" : "Removed {name} from favorites", vars: { name: game.name } });
}

export async function setHidden(game: Game, value: boolean) {
  try { await api.setFlag(game.id, "hidden", value); }
  catch (error) { toast(errorText(error), "warn"); return; }
  patchGame(game.id, { hidden: value });
  toast(value ? t("{name} hidden — restore it in Settings", { name: game.name }) : t("{name} is back in your library", { name: game.name }));
}

export function openGameMenu(game: Game, fromHome = false) {
  if (isGame(game)) set({ gameMenu: game, gameMenuFromHome: fromHome });
}

/** Takes a game off Home's row (issue #15). It stays in the library as it is and comes back when played again. */
export async function removeFromHome(game: Game) {
  const at = Date.now();
  try {
    // A pinned game is unpinned too, or the pin would keep it on the row.
    await commitSettings((settings) => {
      const aster = settings.aster;
      const dates = { ...aster?.homePinAddedAt };
      delete dates[game.id];
      return { ...settings, aster: { ...aster, homeRemovedAt: { ...aster?.homeRemovedAt, [game.id]: at },
        ...(aster?.homePinnedGames ? { homePinnedGames: aster.homePinnedGames.filter((id) => id !== game.id), homePinAddedAt: dates } : {}) } };
    });
  } catch (error) {
    toast(errorText(error), "warn");
    return false;
  }
  toast(t("{name} removed from Home", { name: game.name }));
  return true;
}

export function openGameDetails(game: Game) {
  set({ detailsId: game.id, detailsBackToSearch: get().overlay === "search", overlay: null });
}

export function closeGameDetails(restoreSearch = true) {
  const resumeSearch = restoreSearch && get().detailsBackToSearch;
  set({ detailsId: null, installAsk: null, detailsBackToSearch: false, resumeSearch, ...(resumeSearch ? { overlay: "search" } : {}) });
}

export function closeYouTubeSite() {
  set({ youtubeSiteOpen: false, youtubeSiteBackground: false, youtubeSiteVideo: undefined });
}

export async function launch(game: Game) {
  if (isGame(game)) return openGameDetails(game);
  if (isTauri && game.site === "youtube.com") {
    sound.launch();
    // Andrea, 21 Dec: YouTube opens inside Aster without launchGame, so it was never stamped as used and kept
    // its old place on the Apps shelf. It goes first at once, and the date is saved for the next library read.
    set((s) => ({ games: stampAppUse(s.games, game.id, Math.floor(Date.now() / 1000)) }));
    void api.appOpenedInAster(game.id).catch(() => {});
    return set({ youtubeSiteOpen: true, youtubeSiteBackground: false, overlay: null, gameMenu: null });
  }
  return launchSelected(game);
}

export async function launchFromDetails(game: Game, origin?: ActivityOrigin) {
  if (get().detailsId !== game.id) return;
  return launchSelected(game, origin, true);
}

/** A game launched again goes back to Home: its removal is forgotten. */
function forgetHomeRemoval(id: string) {
  if (!get().settings?.aster?.homeRemovedAt?.[id]) return;
  void commitSettings((settings) => {
    const removed = { ...settings.aster?.homeRemovedAt };
    delete removed[id];
    return { ...settings, aster: { ...settings.aster, homeRemovedAt: removed } };
  }).catch(() => {});
}

async function launchSelected(game: Game, origin?: ActivityOrigin, details = false) {
  if (get().uninstalling.includes(game.id)) return;
  if (game.steamLicenseRevoked && !get().running.some(entry => entry.id === game.id)) {
    const appId = game.steamAppId;
    if (isTauri && game.source === "steam" && typeof appId === "number" && Number.isInteger(appId)
        && appId > 0 && appId <= 0xffffffff && game.sourceId === String(appId) && game.id === `steam:${appId}`) {
      api.log("info", `Steam family steam:${appId}: launch-blocked`);
    }
    toast(t("This game is no longer shared with your account"), "warn");
    return;
  }
  if (!game.installed) {
    if (get().installs[game.id]) return set({ detailsId: game.id });
    // Ask for the destination before starting a new download.
    if (game.managedInstall || game.source === "steam") return set({ detailsId: game.id, installAsk: { id: game.id, anyway: true } });
    if (askStoreAccount(game)) return;
    if (externalInstall(game.source)) {
      toast(t("Opening {store} to install {name}", { store: sourceLabel(game), name: game.name }));
      return startInstall(game, true, undefined, undefined, origin);
    }
    // Its page says whether it's on the account, and installs it or opens the Xbox app.
    if (game.source === "xbox" && !isCatalog(game)) return set({ detailsId: game.id });
    // The store's own installer takes it from here; nothing to launch or track yet.
    try {
      await api.launchGame(game.id);
      toast(t("Opening {store} to install {name}", { store: sourceLabel(game), name: game.name }));
    } catch (e) {
      toast(errorText(e), "warn");
    }
    return;
  }
  const running = get().running.find((entry) => entry.id === game.id);
  if (running) {
    // Resume can return to an existing configurator before the game is detected.
    // A second press on a pending app must never open another instance.
    if (details && isGame(game)) return resumeGameWindow(game.id);
    if (running.detected && !isGame(game)) {
      set((s) => ({ games: stampAppUse(s.games, game.id, Math.floor(Date.now() / 1000)) }));
    }
    return running.detected ? switchTo(game.id) : undefined;
  }
  // Only the title being updated needs its progress page.
  if (game.managedInstall && get().installs[game.id]) return set({ detailsId: game.id });
  // No rumble here: the app takes the focus before the effect ends and the pad kept vibrating.
  // An app just opens its window: the cover flight and "Starting" are for games.
  if (!isGame(game)) {
    sound.launch();
    // Andrea, 16 Dec: the app used last goes first on the Apps shelf at once, as games do on Home.
    set((s) => ({ games: stampAppUse(s.games, game.id, Math.floor(Date.now() / 1000)) }));
    // Marked as opening before the request, so a second quick press doesn't open it twice.
    set((s) => ({ running: [...s.running.filter((r) => r.detected && r.id !== game.id), { id: game.id, startedAt: Date.now() / 1000, detected: false }] }));
    try {
      await api.launchGame(game.id);
    } catch (e) {
      set((s) => ({ running: s.running.filter((r) => r.detected || r.id !== game.id) }));
      toast(errorText(e), "warn");
    }
    return;
  }
  const curtain = get().settings?.aster?.gameMedia?.[game.id]?.curtain;
  const hideCurtain = curtain?.hidden;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const transition = details && !hideCurtain && !document.hidden && !reduced
    ? beginLaunchTransition(curtain, get().settings?.aster?.launchSoundbiteVolume) : undefined;
  if (!transition) sound.launch();
  const pending = { id: game.id, startedAt: Date.now() / 1000, detected: false };
  forgetHomeRemoval(game.id);
  set((s) => ({
    launching: { id: game.id, phase: "starting", transition, request: pending },
    overlay: null,
    running: [...s.running.filter((r) => r.detected || r.id !== game.id), pending],
  }));
  try {
    if (transition) {
      // Only relinquish this particular page. B, a failed launch and an early
      // window switch must also release it, even before React has painted.
      let ownsPage = get().detailsId === game.id;
      const closePage = () => {
        if (!ownsPage) return;
        ownsPage = false;
        if (get().detailsId === game.id) closeGameDetails(false);
      };
      const timer = window.setTimeout(closePage, Math.max(0, transition.started + transition.flightMs - performance.now()));
      const unsubscribe = useStore.subscribe((state) => {
        if (state.detailsId !== game.id || (state.launching?.phase === "starting" && state.launching.request !== pending)) ownsPage = false;
        if (state.launching?.transition === transition) return;
        unsubscribe();
        transition.stop();
        window.clearTimeout(timer);
        if (performance.now() < transition.end) closePage();
      });
    }
    // The animation and the process start together. Never defer the OS request until impact.
    const curtainDelay = reduced ? 0 : Math.max(1, curtain?.finishDelay ?? 1700);
    const remaining = transition && Math.max(0, Math.ceil(transition.end - performance.now()));
    const skipped = await api.launchGame(game.id, hideCurtain ? null : curtainDelay, remaining, (signal, elapsed = 0) => {
      // The native clock continues even when another application has focus.
      // A late sample must not dismiss a new launch, even for this same title.
      set((s) => {
        const current = s.launching;
        if (current?.request !== pending || current.phase !== "starting" || current.revealed) return s;
        if (signal === "dismiss") return { launching: null };
        const hideHold = signal === "reset" ? undefined : { device: signal, started: performance.now() - elapsed };
        return { launching: { ...current, hideHold } };
      });
    });
    if (skipped === "superseded" || skipped === "running") {
      // A newer game may have started while cloud saves were being restored.
      // Release only this request, not the next launch of the same title.
      set((s) => ({
        launching: s.launching?.request === pending ? null : s.launching,
        running: skipped === "running"
          ? s.running.map((r) => r === pending ? { ...r, detected: true } : r)
          : s.running.filter((r) => r !== pending),
      }));
    }
  } catch (e) {
    const { running, launching } = get();
    if (!running.includes(pending)) {
      // game-started may have replaced our row before the reply arrived.
      if (launching?.request === pending) set({ launching: null });
      return;
    }
    if (launching && launching.request !== pending) {
      set({ running: running.filter((r) => r !== pending) });
      return;
    }
    const message = errorText(e);
    const withCurtain = launching?.request === pending && !hideCurtain;
    set((s) => ({
      launching: withCurtain ? { id: game.id, phase: "error", message } : null,
      running: s.running.filter((r) => r !== pending),
    }));
    if (!withCurtain) toast(message, "warn");
  }
}

export function isRunning(id: string) {
  return get().running.some((r) => r.id === id);
}

/** Back into a running game, as the taskbar would. */
export async function switchTo(id: string) {
  // Andrea, 14 Dec: no notice about an app in the background, being closed or closed.
  await api.switchToGame(id);
}

/** Explicit Resume from the game page or the Control Center. Never launch a replacement. */
export async function resumeGameWindow(id: string) {
  try {
    if (!await api.switchToGame(id)) toast(t("Could not return to the game"), "warn");
  } catch (error) {
    toast(errorText(error), "warn");
  }
}

const notClosing = (s: State, id: string) => s.closing.filter((x) => x !== id);

function finishRunning(id: string) {
  const session = get().running.find((entry) => entry.id === id && entry.detected);
  // The folder read that follows can arrive later. Keep the session's recency in the same
  // update that drops the running flag, so the cover stays put between those events.
  if (session) libraryScanVersion++;
  set((state) => ({
    ...(session ? { games: state.games.map((game) => game.id === id && isGame(game) && (game.lastPlayed ?? 0) < session.startedAt
      ? { ...game, lastPlayed: session.startedAt } : game) } : {}),
    running: state.running.filter((entry) => entry.id !== id),
    launching: state.launching?.id === id ? null : state.launching,
    closing: notClosing(state, id),
  }));
}

/** The game gets a few seconds to quit by itself; "game-stopped" then says it's gone. */
export async function closeRunning(id: string) {
  if (get().closing.includes(id)) return;
  const closingSession = get().running.find((entry) => entry.id === id);
  set((s) => ({ closing: [...s.closing, id] }));
  try {
    await api.closeGame(id);
  } catch (e) {
    toast(errorText(e), "warn");
    return set((s) => ({ closing: notClosing(s, id) }));
  }
  // A launch that never got going is simply dropped, with no "game-stopped" to follow.
  try {
    const left = await api.runningGames();
    if (!left.some((r) => r.id === id)) {
      const current = get().running.find((entry) => entry.id === id);
      if (current && current.startedAt !== closingSession?.startedAt) return set((s) => ({ closing: notClosing(s, id) }));
      finishRunning(id);
      if (current?.detected) await refreshLibrary();
      return;
    }
  } catch {
    return set((s) => ({ closing: notClosing(s, id) }));
  }
  // A game that ignores the request must not leave «Close game» dead: it can be asked again.
  setTimeout(() => { if (get().closing.includes(id)) set((s) => ({ closing: notClosing(s, id) })); }, 20_000);
}

export function wireEvents() {
  let frontEventReceived = false;
  api.appInFront().then((appInFront) => { if (!frontEventReceived) set({ appInFront }); }, () => {});
  const offs = [
    // «Turn off controller» on a pad the PC cannot turn off (on a cable, or on a receiver Windows sees as wired).
    api.on("aster-pad-power-off-failed", () => toast(t("This controller cannot be turned off from the PC. Hold its main button to turn it off."), "warn")),
    // Andrea, 21 Dec: Home + Start (or the Home combination + RT) turns the pad's mouse and keyboard on or off for
    // the program in front, games included, until it is pressed again or that program ends. An app's Properties
    // keep its default. The answer shows above whatever is in front, in signs: a mouse and keyboard, or the controller.
    api.on("aster-pad-control-toggle", (payload) => {
      const media = { overGame: true, padControl: { mouse: payload === true } };
      const text = payload === true ? "Mouse and keyboard with the controller: on"
        : payload === false ? "Mouse and keyboard with the controller: off" : "Aster already works with the controller";
      notify(t(text), "info", "system", false, media);
    }),
    api.on("game-achievement-unlocked", (payload) => {
      const event = payload as { achievementName?: unknown; gameTitle?: unknown; gameId?: unknown; eventId?: unknown; icon?: unknown; provider?: unknown; description?: unknown } | null;
      if (typeof event?.achievementName !== "string" || typeof event.gameTitle !== "string" || typeof event.provider !== "string"
        || !Object.prototype.hasOwnProperty.call(ACHIEVEMENT_PROVIDERS, event.provider)) return;
      // Andrea, 19 Dec: the title is the achievement's name alone, for every store; the banner already says what it is.
      notify(event.achievementName.trim() || t("Achievement unlocked"), "good", "achievements", false, {
        // Andrea, 15 Dec: under the name goes what the achievement is for; the game only when the source gives no description.
        kind: "achievement", detail: typeof event.description === "string" && event.description.trim() ? event.description.trim().slice(0, 240) : event.gameTitle,
        gameTitle: event.gameTitle.trim(), provider: event.provider as AchievementProvider,
        gameId: typeof event.gameId === "string" && event.gameId.length <= 512 ? event.gameId : undefined,
        eventId: typeof event.eventId === "string" && /^[a-f0-9]{64}$/.test(event.eventId) ? event.eventId : undefined,
        // A web picture, or a trophy picture Aster keeps on this PC (RPCS3); Rust sends no other file.
        icon: typeof event.icon === "string" && (event.icon.startsWith("https://") || /^[a-z]:\\/i.test(event.icon)) ? event.icon : null,
      });
    }),
    // Andrea, 21 Dec: a GOG game's box with only OK, hidden by its fullscreen window, was answered by Aster
    // (gog_dialog.rs). What it said stays readable here, over the game.
    api.on("game-message-closed", (payload) => {
      const event = payload as { gameId?: unknown; name?: unknown; text?: unknown } | null;
      if (typeof event?.gameId !== "string" || event.gameId.length > 512) return;
      const name = typeof event.name === "string" && event.name.trim() ? event.name.trim() : "GOG";
      const text = typeof event.text === "string" ? event.text.trim().slice(0, 240) : "";
      notify({ key: "Aster pressed OK on a message from {name}", vars: { name } }, "info", "system", false,
        { ...gameNoticeMedia({ id: event.gameId }), detail: text || name, overGame: true });
    }),
    api.on("notice-overlay-deferred", (payload) => showWaitingAchievement(payload)),
    api.on("game-started", (id) => {
      set((s) => ({
        running: s.running.some((r) => r.id === id)
          ? s.running.map((r) => (r.id === id ? { ...r, detected: true } : r))
          : [...s.running, { id: id as string, startedAt: Date.now() / 1000, detected: true }],
        launching: !isTauri && s.launching?.id === id ? { id: id as string, phase: "started" } : s.launching,
      }));
      // Andrea, 14 Dec: no notice for an app that has just opened.
    }),
    api.on("steam-license-error", () => toast(t("Could not verify the license"), "warn")),
    // A Steam update downloaded with Aurelia's session waits for Steam to be free before it goes in.
    api.on("steam-update-ready", (id) => {
      const game = typeof id === "string" ? gameById(id) : undefined;
      if (game) toast(t("The update for {name} is ready. It goes in as soon as Steam is free", { name: game.name }), "info", "installs", game.id);
    }),
    api.on("steam-dlc-ready", (id) => {
      const game = typeof id === "string" ? gameById(id) : undefined;
      if (game) toast(t("The DLC for {name} is downloaded. It goes in as soon as Steam is free", { name: game.name }), "info", "installs", game.id);
    }),
    api.on("steam-files-checked", (payload) => {
      const result = payload as { id?: string; ok?: boolean; error?: string };
      const game = result.id ? gameById(result.id) : undefined;
      if (!game) return;
      if (result.ok) toast(t("{name}: files checked", { name: game.name }), "info", "installs", game.id);
      else toast(t("Couldn't check the files of {name}: {error}", { name: game.name, error: errorText(result.error ?? "") }), "warn", "installs", game.id);
    }),
    api.on("ubisoft-files-checked", (payload) => {
      const result = payload as { id?: string; ok?: boolean; bad?: number; repaired?: number };
      const game = result.id ? gameById(result.id) : undefined;
      if (!game) return;
      if (!result.ok) toast(t("{name}: some files differ. Update the game to repair them", { name: game.name }), "warn", "installs", game.id);
      else if (result.repaired) toast(t(result.repaired === 1 ? "{name}: 1 file repaired" : "{name}: {n} files repaired", { name: game.name, n: result.repaired }), "info", "installs", game.id);
      else toast(t("{name}: files checked", { name: game.name }), "info", "installs", game.id);
    }),
    api.on("ubisoft-connect-unavailable", () => {
      // Shown once: this Windows account can't give Aster administrator rights.
      toast(t("Ubisoft Connect can't be told about games Aster installs on this Windows account, because it has no administrator rights. Games that need Ubisoft Connect start on their own and may ask for it."), "warn", "system");
    }),    api.on("ubisoft-sign-in-lost", () => {
      // Sent once, only when Ubisoft refused the saved session: a slow or offline Ubisoft never gets here.
      toast(t("Ubisoft signed Aster out. Sign in again in Settings › Accounts to install and update Ubisoft games from Aster."), "warn", "system");
      void api.getLibrary(false).then((games) => set({ games }), () => {});
    }),
    api.on("xbox-sign-in-lost", () => {
      // Sent once in a run, only when Xbox refused the saved sign-in.
      toast(t("Your Xbox sign-in expired. Sign in again in Settings › Accounts to keep your Xbox library up to date."), "warn", "system");
    }),
    api.on("game-launch-client", (id) => {
      set((s) => ({
        launching: s.launching && s.launching.id === id && s.launching.phase === "starting"
          ? { ...s.launching, message: t("Waiting for Steam…") } : s.launching,
      }));
    }),
    api.on("game-curtain-released", (id) => {
      set((s) => ({
        launching: s.launching && s.launching.id === id && s.launching.phase === "starting"
          ? { ...s.launching, revealed: true } : s.launching,
      }));
    }),
    api.on("game-window-ready", (id) => {
      set((s) => ({
        launching: s.launching && s.launching.id === id && s.launching.phase === "starting"
          ? { id: id as string, phase: "started", revealed: s.launching.revealed } : s.launching,
      }));
    }),
    api.on("game-stopped", async (payload) => {
      const { id } = payload as { id: string };
      finishRunning(id);
      await refreshLibrary();
    }),
    api.on("aster-pad-elsewhere", (payload) => { padElsewhere = payload === true; }),
    api.on("front-app", (payload) => {
      frontEventReceived = true;
      set({ appInFront: payload === true });
    }),
    api.on("install-progress", (payload) => void installProgress(payload as InstallProgress)),
    api.on("game-uninstalled", (payload) => void gameUninstalled(payload as string)),
    api.on("cover-cache-updated", () => {
      void refreshLibrary().catch(() => {});
    }),
    api.on("cloud-saves", (payload) => {
      const { gameId, name, outcome, store: source } = payload as { gameId: string; name: string; outcome: string; store?: string };
      const store = source === "epic" ? "Epic Games" : "GOG";
      if (outcome === "downloaded") toast(t("{store} saves restored for {name}", { name, store }), "good", "system", gameId);
      else if (outcome === "uploaded") toast(t("Saves for {name} uploaded to {store}", { name, store }), "good", "system", gameId);
      // A conflict is never a toast: the player chooses the copy in SaveConflictSheet.
    }),
    api.on("linked-library-refreshed", () => {
      void refreshLibrary().catch(() => {});
    }),
    api.on("emulator-startup-failed", (id) => {
      if (typeof id !== "string") return;
      handedOff = !document.hasFocus();
      set((s) => ({
        failedEmulatorIds: s.failedEmulatorIds.includes(id) ? s.failedEmulatorIds : [...s.failedEmulatorIds, id],
        running: s.running.filter((game) => game.id !== id),
        launching: s.launching?.id === id ? null : s.launching,
      }));
      toast(t("The emulator opened a dialog before the game started."), "warn");
    }),
    api.on("game-not-responding", (payload) => {
      const { id, name } = payload as { id: string; name: string };
      // The game is left running: it may still be saving. Close game in the quick menu ends it.
      toast(name ? t("{name} isn’t responding. You can close it with Close game.", { name })
        : t("The game isn’t responding. You can close it with Close game."), "warn", "system", id);
    }),
    api.on("steam-sign-in-lost", () => {
      // Sent once, only when Steam refused the saved sign-in: a slow or offline Steam never gets here.
      toast(t("Steam signed Aster out. Sign in again in Settings › Accounts to keep your library and playtime up to date."), "warn", "system");
      void api.accountsStatus().then((accounts) => set({ accounts }), () => {});
    }),
    api.on("emulator-startup-released", (id) => {
      set((s) => ({ failedEmulatorIds: s.failedEmulatorIds.filter((game) => game !== id) }));
    }),
    api.on("game-launch-timeout", (id) => {
      handedOff = !document.hasFocus();
      // Without the curtain there is no scene to say it: the same words go in a notice.
      if (get().launching?.id === id && get().settings?.aster?.gameMedia?.[id as string]?.curtain?.hidden) {
        toast(t("If the game opened, you’re all set"));
      }
      set((s) => ({
        running: s.running.filter((r) => r.id !== id || r.detected),
        launching: s.launching?.id === id ? { id: id as string, phase: "timeout" } : s.launching,
      }));
    }),
  ];
  return () => offs.forEach((off) => off());
}

/** Asks the Store until it says yes: the player may have subscribed in the meantime. */
export async function checkAccess(game: Game) {
  if (get().access[game.id]) return true;
  const access = await api.installAccess(game.id).catch(() => null);
  set((s) => ({ access: { ...s.access, [game.id]: access } }));
  return access;
}

/** A Ubisoft game Aster could install itself if the account were signed in: asks for it instead of
 *  opening Ubisoft Connect. */
export function askStoreAccount(game: Game) {
  if (game.source !== "ubisoft" || game.installed || game.managedInstall || get().installs[game.id]) return false;
  set({ accountAsk: game.id });
  return true;
}

/** Ubisoft Connect installs it: the player chose it, or Aster's own install of this game didn't work. */
export function installThroughClient(id: string) {
  const game = gameById(id);
  set({ accountAsk: null });
  if (!game || game.installed) return;
  toast(t("Opening {store} to install {name}", { store: sourceLabel(game), name: game.name }));
  void startInstall(game, true, undefined, { client: true });
}

/** Epic's answers that mean Aster has no download for this game: Epic's own launcher can still install it, on a PC that has it. */
const epicClientFallback = new Set(["epic.no_download", "epic.catalog_missing"]);

/** Ubisoft's answers that end Aster's own install before it downloads anything: Ubisoft Connect can still do it. */
const ubisoftClientFallback = new Set(["ubisoft.unavailable", "ubisoft.no_download", "ubisoft.not_owned"]);

/** Signs in on Ubisoft's page, then goes on with Aster's own install. */
export async function installWithAccount(id: string) {
  await linkUbisoftAccount();
  set({ games: await api.getLibrary(false) });
  // Closed or changed while the sign-in was open: the account stays, nothing starts.
  if (get().accountAsk !== id) return;
  const game = gameById(id);
  set({ accountAsk: null });
  if (!game || game.installed) return;
  if (get().installs[id]?.state === "paused") return startInstall(game, true);
  set({ detailsId: id, installAsk: { id, anyway: true } });
}

/** Windows downloads any game it's asked to, and only refuses it at launch, so this asks first. */
export async function startInstall(game: Game, anyway = false, chosen?: string[], options?: StoreInstallChoice, origin?: ActivityOrigin): Promise<void> {
  if (isCatalog(game) && game.tags?.includes("external")) return launchSelected(game, origin);
  const previous = get().installs[game.id];
  if (previous && previous.state !== "paused") return;
  // Absence from a startup scan can mean a disconnected library. Replace
  // an abandoned date only on a new, explicit Steam destination choice.
  const newSteamInstall = game.source === "steam" && !previous && !!options?.location;
  if (!game.installed && (newSteamInstall || !installStarts.has(game.id))) {
    installStarts.set(game.id, Math.floor(Date.now() / 1000));
  }
  // Only an explicit install can enqueue a new loan. Keep its context on
  // this pending row, never in the saved list or a separate game cache.
  const loan = game.source === "steam" && !game.installed && options?.location && (game.steamFamilyCopies ?? 0) > 0;
  set((s) => ({ installs: { ...s.installs, [game.id]: {
    id: game.id, state: "pending", percent: 0, downloaded: 0, total: 0,
    queuedLoanFor: loan && s.accounts?.steam.connected ? s.accounts.steam.user : undefined,
  } } }));
  rememberInstalls();
  const pending = get().installs[game.id];
  const denied = !anyway && (await checkAccess(game)) === false;
  if (game.source === "steam" && get().installs[game.id] !== pending) return;
  if (denied) return dropInstall(game.id);
  // Cancel pressed while access was being checked: the download must not start after it.
  const now = get().installs[game.id];
  if (!now || now.state === "canceling") return dropInstall(game.id);
  try {
    if (origin && !previous && get().installs[game.id]) rememberActivityOrigin(`install:${game.id}`, origin);
    await api.installGame(game.id, chosen, options);
  } catch (e) {
    if (game.source === "steam" && get().installs[game.id] !== now) return;
    if (previous?.state === "paused" && game.managedInstall && !game.installed) {
      // A refused resume leaves the journal in place. Never overwrite progress
      // that the native queue has already published for another request.
      if (get().installs[game.id] !== now) return;
      set((s) => ({ installs: { ...s.installs, [game.id]: previous } }));
    } else dropInstall(game.id);
    // The saved Ubisoft session is gone: the sign-in opens here, not somewhere in Settings.
    if (game.source === "ubisoft" && String(e instanceof Error ? e.message : e).startsWith("Sign in to Ubisoft")) {
      return set({ accountAsk: game.id });
    }
    const feedback = launcherInstallFeedback(game.source, e);
    if (feedback) toast(feedback, "warn", "installs", game.id);
    else toast(errorText(e), "warn", "installs", game.id);
  }
}

const storeUpdateQueue: StoreUpdate[] = [];
const currentStoreUpdates = new Map<UpdateSource, string>();
const nativeStoreUpdates = new Map<string, UpdateSource>();
const installEventsBeforeSnapshot = new Set<string>();
let installSnapshotReady = false;

function removeQueuedStoreUpdate(id: string) {
  const index = storeUpdateQueue.findIndex(update => update.id === id);
  if (index < 0) return false;
  storeUpdateQueue.splice(index, 1);
  return true;
}

function rememberNativeUpdate(progress: InstallProgress) {
  if (!progress.update) return;
  const source = progress.updateSource ?? gameById(progress.id)?.source;
  if (source === "steam" || source === "epic" || source === "gog" || source === "ubisoft" || source === "amazon" || source === "xbox" || source === "battlenet" || source === "ea") {
    nativeStoreUpdates.set(progress.id, source);
    removeQueuedStoreUpdate(progress.id);
  }
}

function restoreInstallSnapshot(list: InstallProgress[]) {
  const untouched = list.filter(progress => !installEventsBeforeSnapshot.has(progress.id));
  untouched.forEach(rememberNativeUpdate);
  set(state => ({ installs: { ...state.installs, ...Object.fromEntries(untouched.map(progress => [progress.id, progress])) } }));
  installSnapshotReady = true;
  installEventsBeforeSnapshot.clear();
  for (const source of new Set(storeUpdateQueue.map(item => item.source))) void runNextStoreUpdate(source);
}

export function startStoreUpdate(update: StoreUpdate) {
  const { id, source, version } = update;
  const game = gameById(id);
  if (!update.actionable || !game?.installed || game.source !== source || get().installs[id] || get().uninstalling.includes(id)) return;
  if ((source === "epic" || source === "gog" || source === "ubisoft" || source === "amazon") && (!game.managedInstall || !version)) return;
  set((state) => ({ installs: { ...state.installs, [id]: { id, update: true,
    state: "pending", percent: 0, downloaded: 0, total: 0 } } }));
  storeUpdateQueue.push(update);
  void runNextStoreUpdate(source);
}

/** Update all, for Steam: every update goes into Steam's own queue at once, scheduled ones included
 * (Andrea, 9 Dec), and Steam works through it; each row follows its game as Steam gets to it. */
export async function startSteamUpdates(updates: StoreUpdate[]) {
  const ids = Array.from(new Set(updates.filter(update => {
    if (update.source !== "steam" || !update.actionable || get().installs[update.id] || get().uninstalling.includes(update.id)) return false;
    const game = gameById(update.id);
    return game?.source === "steam" && game.installed && !game.steamLicenseRevoked;
  }).map(update => update.id)));
  if (!ids.length) return;
  const pending = Object.fromEntries(ids.map(id => [id, { id, update: true,
    updateSource: "steam" as const, state: "pending" as const, percent: 0, downloaded: 0, total: 0 }]));
  set(state => ({ installs: { ...state.installs, ...pending } }));
  let taken: string[] | undefined;
  try {
    taken = await api.queueSteamUpdates(ids);
  } catch (error) {
    if (!ids.some(id => get().installs[id] === pending[id])) return;
    toast(t("Couldn't update {name}: {error}", { name: "Steam", error: steamUpdateError(error) }), "warn", "installs");
  }
  // A native event or a newer request can replace the placeholder before the reply.
  const left = ids.filter(id => !taken?.includes(id) && get().installs[id] === pending[id]);
  left.forEach(id => { if (get().installs[id] === pending[id]) dropInstall(id); });
  if (left.length && taken) toast(t("Steam didn't take {count} updates", { count: left.length }), "warn", "installs");
}

/** Without Steam's own control, updates go through the account signed in inside Aster: say so, instead of
 * a control the player has never heard of. */
function steamUpdateError(error: unknown) {
  return !get().accounts?.steam.connected && String(error instanceof Error ? error.message : error).includes("background update control isn't available")
    ? t("Sign in to Steam") : errorText(error);
}

// A Steam status event can change the action before the previous request settles.
const pendingSteamControls = new Set<string>();

async function sendSteamControl(id: string, send: () => Promise<void>, failed: (error: unknown) => void) {
  if (pendingSteamControls.has(id)) return;
  pendingSteamControls.add(id);
  try {
    await send();
  } catch (error) {
    failed(error);
  } finally {
    pendingSteamControls.delete(id);
  }
}

// Steam owns the transfer. Keep its last confirmed state until it reports the pause.
export function pauseSteamTransfer(id: string) {
  void sendSteamControl(id, () => api.cancelInstall(id), error => toast(errorText(error), "warn", "installs", id));
}

/** A on a download paused in Steam: Steam resumes it. */
export function resumeSteamTransfer(id: string) {
  void sendSteamControl(id, () => api.resumeSteamTransfer(id), error =>
    toast(t("Couldn't resume {name}: {error}", { name: gameById(id)?.name ?? id, error: errorText(error) }), "warn", "installs", id));
}

async function runNextStoreUpdate(provider: UpdateSource) {
  if (!installSnapshotReady) return;
  // Managed updates and new installs share the native store queue. A second
  // queue here would let a later install overtake an earlier update.
  // Battle.net and the EA app keep their own queues too: every update goes to the client at once and Aster follows each one.
  if (provider === "epic" || provider === "gog" || provider === "ubisoft" || provider === "amazon" || provider === "steam" || provider === "battlenet" || provider === "ea") {
    const ready = storeUpdateQueue.filter(item => item.source === provider);
    for (const { id, version } of ready) {
      if (!removeQueuedStoreUpdate(id)) continue;
      // A paused Steam title must not block submission to Steam's own queue.
      const pending = provider === "steam" ? get().installs[id] : undefined;
      const request = provider === "steam" ? api.startSteamUpdate(id)
        : provider === "battlenet" ? startBattlenetUpdate(id) : provider === "ea" ? startEaUpdate(id)
        : api.startManagedUpdate(id, version ?? "");
      void request.catch(error => {
        // A newer transfer confirmed by the native queue owns the row now.
        if (provider === "steam" ? !pending || get().installs[id] !== pending : nativeStoreUpdates.get(id) === provider) return;
        dropInstall(id);
        toast(t("Couldn't update {name}: {error}", { name: gameById(id)?.name ?? id, error: provider === "steam" ? steamUpdateError(error) : errorText(error) }), "warn", "installs", id);
      });
    }
    return;
  }
  if (currentStoreUpdates.has(provider) || [...nativeStoreUpdates.values()].includes(provider)) return;
  const index = storeUpdateQueue.findIndex(update => update.source === provider);
  if (index < 0) return;
  const [item] = storeUpdateQueue.splice(index, 1);
  const { id, source, version } = item;
  currentStoreUpdates.set(source, id);
  try {
    if (source === "xbox") await api.startXboxUpdate(id);
    else if (version) await api.startManagedUpdate(id, version);
  } catch (error) {
    dropInstall(id);
    toast(t("Couldn't update {name}: {error}", { name: gameById(id)?.name ?? id, error: errorText(error) }), "warn", "installs", id);
    finishStoreUpdate(id);
  }
}

function finishStoreUpdate(id: string) {
  const current = Array.from(currentStoreUpdates).find(([, active]) => active === id);
  const source = nativeStoreUpdates.get(id) ?? current?.[0];
  nativeStoreUpdates.delete(id);
  if (current) currentStoreUpdates.delete(current[0]);
  if (source) void runNextStoreUpdate(source);
}

/** Cancels at once while there's nothing to lose yet, and asks once there is. */
export function askCancel(game: Game) {
  const install = get().installs[game.id];
  if (!install || install.state === "canceling" || install.state === "done") return;
  if (launcherTracksInstall(game)) {
    if (canStopLauncherWait(game, install)) set({ cancelAsk: game.id });
    return;
  }
  if (!game.managedInstall && (game.source === "steam" || externalInstall(game.source))) {
    return void api.cancelInstall(game.id).catch((e) => toast(errorText(e), "warn", "installs", game.id));
  }
  if (install.downloaded < 1024 ** 2 && !(game.managedInstall && install.state === "paused")) return void cancelInstall(game);
  set({ cancelAsk: game.id });
}

export async function cancelInstall(game: Game) {
  const before = get().installs[game.id];
  if (!before || before.state === "canceling" || before.state === "done") return;
  if (removeQueuedStoreUpdate(game.id)) {
    dropInstall(game.id);
    return;
  }
  const mark = (state: InstallProgress["state"]) =>
    set((s) => (s.installs[game.id] ? { installs: { ...s.installs, [game.id]: { ...s.installs[game.id], state } } } : s));
  mark("canceling");
  try {
    await api.cancelInstall(game.id);
    if (canStopLauncherWait(game, before) && get().installs[game.id]?.state === "canceling") dropInstall(game.id);
  } catch (e) {
    mark(before.state);
    toast(errorText(e), "warn", "installs", game.id);
  }
}

function dropInstall(id: string) {
  installStarts.delete(id);
  set((s) => {
    const { [id]: _, ...rest } = s.installs;
    return { installs: rest };
  });
  rememberInstalls();
}

/** Keep the last speed sample's timestamp when a report adds no information. */
function sameInstall(a: State["installs"][string], b: State["installs"][string]) {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)] as (keyof typeof a)[]);
  for (const key of keys) if (key !== "at" && a[key] !== b[key]) return false;
  return true;
}

/** The download's speed, smoothed: Windows reports in bursts. */
function pace(was: InstallProgress | undefined, p: InstallProgress) {
  const at = Date.now();
  if (p.state !== "downloading" || was?.state !== p.state) return { at, speed: 0 };
  if (!was.at || p.downloaded < was.downloaded || downloadComplete(p)) return { at, speed: 0 };
  if (!p.downloaded) return { at: was.at, speed: 0 };
  const seconds = (at - was.at) / 1000;
  const got = p.downloaded - was.downloaded;
  if (seconds <= 0) return { at: was.at, speed: was.speed ?? 0 };
  if (got <= 0) return { at: was.at, speed: seconds >= 10 ? 0 : was.speed ?? 0 };
  const now = got / seconds;
  return { at, speed: was.speed ? was.speed * 0.8 + now * 0.2 : now };
}

/** A scan already under way may predate what just changed, so this one waits its turn. */
async function rescanFresh(onLibraryReady?: () => void) {
  while (get().scanning) await new Promise((r) => setTimeout(r, 400));
  await rescan(true, false, onLibraryReady);
}

// A store's own uninstall has no event that says it is done: a second press within a few seconds would open
// the store's dialog twice, so it is ignored.
const uninstallAsked = new Map<string, number>();
export async function uninstall(game: Game) {
  const last = uninstallAsked.get(game.id) ?? 0;
  if (Date.now() - last < 4000 || get().uninstalling.includes(game.id) || get().installs[game.id]?.state === "done") return;
  uninstallAsked.set(game.id, Date.now());
  // An EA game has its own uninstaller, which Aster runs; without one the EA app opens instead.
  // A Ubisoft game is removed by Aster itself, whoever installed it.
  const inStore = !game.managedInstall && ["itch", "battlenet", "gog"].includes(game.source);
  const opening = () => toast(t("Opening {store} to uninstall {name}", { store: sourceLabel(game), name: game.name }));
  const activity = game.source === "steam" || game.source === "ea" || game.source === "ubisoft" ? trackActivityTransfer({
    id: `uninstall:${game.id}`, kind: "uninstall", gameId: game.id, state: "processing",
    icon: "uninstall-games", title: game.name, secondary: t("Uninstalling…"),
    open: () => set({ detailsId: game.id, overlay: null }),
  }) : undefined;
  try {
    // Games Aster installed itself, from GOG too, are removed by Aster without opening the store.
    if (inStore) opening();
    else set(s => ({ uninstalling: [...s.uninstalling, game.id] }));
    if (await api.uninstallGame(game.id) && !inStore) {
      set(s => ({ uninstalling: s.uninstalling.filter(id => id !== game.id) }));
      opening();
    }
    // Steam resolves only after the native library check confirms removal. Use that
    // reply once, even if the corresponding broadcast was delayed or lost.
    if (game.source === "steam") void gameUninstalled(game.id, game);
  } catch (e) {
    if (get().uninstalling.includes(game.id)) set(s => ({ uninstalling: s.uninstalling.filter(id => id !== game.id) }));
    toast(t("Couldn't uninstall {name}: {error}", { name: game.name, error: errorText(e) }), "warn", "installs", game.id);
  } finally {
    activity?.finish();
  }
}

async function gameUninstalled(id: string, confirmedSteamGame?: Game) {
  // Broadcasts carry only an ID. A late one must not remove a reinstalled copy
  // or complete a later request. Other windows still receive the broadcast.
  if (!confirmedSteamGame && id.startsWith("steam:") && uninstallAsked.has(id)) return;
  const game = confirmedSteamGame ?? gameById(id);
  if (game && isGame(game)) uninstalledGames.set(id, libraryIdentity(game));
  // The open page moves to the catalog's copy, with its Install button, if the game has one.
  const copy = game && get().catalog.find((c) => gamePassGames([game], [c])[0].id === id);
  const media = game ? gameNoticeMedia(game, copy?.id ?? id) : undefined;
  const open = get().detailsId;
  set((s) => ({
    uninstalling: s.uninstalling.filter(current => current !== id),
    games: s.games.filter((g) => g.id !== id),
    // Andrea, 24 Dec (The Saboteur): the page he was moved to still offered «Uninstall», and he pressed it
    // again. The catalog's copy of a game just removed is not installed, whatever the catalog last said.
    catalog: copy?.installed ? s.catalog.map((c) => c.id === copy.id ? { ...c, installed: false } : c) : s.catalog,
    detailsId: s.detailsId === id ? copy?.id ?? null : s.detailsId,
  }));
  if (open === id) api.log("info", `[ui] uninstalled ${id}: page open on ${open ?? "none"}, now on ${get().detailsId ?? "none"} (in the library: ${!!game}, catalog copy: ${copy?.id ?? "none"})`);
  if (game) notify(t("{name} was uninstalled", { name: game.name }), "good", "installs", false, media);
  await rescanFresh();
}

async function installProgress(p: InstallProgress) {
  if (p.state === "done" && get().installs[p.id]?.state === "done") return;
  const game = gameById(p.id);
  if (!installSnapshotReady) installEventsBeforeSnapshot.add(p.id);
  if (["done", "canceled", "error", "untracked"].includes(p.state)) {
    if (p.update) removeQueuedStoreUpdate(p.id);
    finishStoreUpdate(p.id);
  } else rememberNativeUpdate(p);
  if (p.state === "untracked") {
    dropInstall(p.id);
    const feedback = game && launcherInstallFeedback(game.source, p.error);
    if (feedback) toast(feedback, "warn", "installs", p.id);
    return;
  }
  const freshStart = !get().installs[p.id] && game && !game.installed && !installStarts.has(p.id);

  if (p.state === "error" || p.state === "canceled") {
    const queued = get().installs[p.id];
    dropInstall(p.id);
    if (!game) {
      // Ticket::verify checks Steam's active account before looking up the
      // game. A refresh can already have removed a returned loan by then.
      const steam = get().accounts?.steam;
      const revoked = "This game is no longer shared with your account";
      if (p.state === "error" && !p.update && queued?.state === "pending" && !queued.update &&
          queued.queuedLoanFor !== undefined && steam?.connected && steam.user === queued.queuedLoanFor &&
          (p.errorCode === "steam.game_unavailable" || p.errorCode === "steam.license_revoked")) {
        toast(t(revoked), "warn", "installs");
      }
      return;
    }
    // Andrea, 23 Dec: when Aster's own way doesn't work, the other program's right screen opens instead of an error.
    if (p.state === "error" && !p.update && !game.installed && game.source === "ubisoft" && ubisoftClientFallback.has(p.errorCode ?? "")) {
      api.log("info", `install ${game.id}: Aster's own install ended with ${p.errorCode}, Ubisoft Connect opens`);
      return installThroughClient(game.id);
    }
    if (p.state === "error" && !p.update && !game.installed && game.source === "epic" && epicClientFallback.has(p.errorCode ?? "")) {
      // Without Epic's launcher on this PC the player reads why Aster's install ended, as before.
      void api.installGame(game.id, undefined, { client: true }).then(() => {
        api.log("info", `install ${game.id}: Aster's own install ended with ${p.errorCode}, Epic's launcher opens`);
        toast(t("Opening {store} to install {name}", { store: sourceLabel(game), name: game.name }));
      }, () => toast(t("Couldn't install {name}: {error}", { name: game.name, error: errorText(p.error ?? "") }), "warn", "installs", game.id));
      return;
    }
    if (p.state === "error") return toast(t(game.installed ? "Couldn't update {name}: {error}" : "Couldn't install {name}: {error}",
      { name: game.name, error: errorText(p.error ?? "") }), "warn", "installs", game.id);
    return toast(t(game.installed ? "Update canceled: {name}" : "Install canceled: {name}", { name: game.name }), "info", "installs", game.id);
  }
  if (p.state === "paused" && p.error && game?.managedInstall && !game.installed) {
    const before = get().installs[p.id];
    if (before?.state !== "canceling" && !(before?.state === "paused" && before.error === p.error)) {
      toast(t("Couldn't install {name}: {error}", { name: game.name, error: errorText(p.error) }), "warn", "installs", game.id);
    }
  }
  if (p.state !== "done") {
    set((s) => {
      const was = s.installs[p.id];
      // Windows goes on reporting progress for a moment after being told to cancel.
      const state = was?.state === "canceling" && p.state !== "done" ? "canceling" : p.state;
      const queuedLoanFor = state === "pending" && !p.update && s.accounts?.steam.connected &&
        (!game || (!game.installed && (game.steamFamilyCopies ?? 0) > 0)) ? was?.queuedLoanFor : undefined;
      const next = { ...p, update: p.update ?? was?.update, state, queuedLoanFor, ...pace(was, p) };
      if (was && sameInstall(was, next)) return s;
      return { installs: { ...s.installs, [p.id]: next } };
    });
    if (freshStart) {
      installStarts.set(p.id, Math.floor(Date.now() / 1000));
      rememberInstalls();
    }
    return;
  }
  const completed = Math.floor(Date.now() / 1000);
  const update = p.update || get().installs[p.id]?.update;
  const freshInstall = !update && (freshStart || installStarts.has(p.id));
  const steam = p.id.startsWith("steam:");
  // Keep the Steam button stable while the manifest is being rescanned.
  const finished = steam ? { ...get().installs[p.id], ...p, state: "done" as const, percent: 100 } : undefined;
  if (finished) {
    installStarts.delete(p.id);
    set((s) => ({ installs: { ...s.installs, [p.id]: finished } }));
    rememberInstalls();
  } else dropInstall(p.id);
  const scanVersion = libraryScanVersion;
  if (!steam && game && (freshInstall || update)) gameDownloadNotice(game, update ? "Update complete" : "Download complete");
  if (finished) {
    // A playable game should not wait for artwork and other store catalogs.
    let recorded: Promise<void> | undefined;
    const publish = () => {
      if (get().installs[p.id] !== finished || scanVersion === libraryScanVersion) return;
      const installed = get().games.find(entry => entry.id === p.id && entry.source === "steam");
      if (!installed?.installed) return;
      dropInstall(p.id);
      // DLC put in through the update queue say so, not «Update complete».
      if (freshInstall || update) gameDownloadNotice(installed, p.content === "dlc" ? "DLC installed" : update ? "Update complete" : "Download complete");
      if (freshInstall) recorded = recordInstalled(installed, completed);
    };
    try {
      await rescanFresh(publish);
      publish();
      await recorded;
    } finally {
      if (get().installs[p.id] === finished) dropInstall(p.id);
    }
    return;
  }
  await rescanFresh();
  // The open page moves to the library's copy, which can play; until then it says "Installed".
  const own = game && (isCatalog(game) ? gamePassGames(get().games, [game])[0] : get().games.find(g => g.id === p.id) ?? ownCopy(game));
  if (own && freshInstall) await recordInstalled(own, completed);
  if (own && own.id !== p.id) {
    set((s) => ({ detailsId: s.detailsId === p.id ? own.id : s.detailsId }));
  }
}

export function sourceLabel(game: Game) {
  // Andrea, 11 Dec (E66): an emulated game says which console it is, not «Local games».
  if (game.emulationPlatform) return t(emulationConsoleName(game.emulationPlatform));
  const partner = gamePassPartner(game);
  return partner === "riot" ? "Riot Games" : t(SOURCE_NAME[partner ?? game.source]);
}

// Andrea, 22 Dec: while a music folder is read file by file (a new folder, a refresh, the one reading after
// an update) the activity menu shows it with its progress, as it does for the other libraries.
if (isTauri) {
  let reading: ReturnType<typeof trackActivityTransfer> | undefined;
  void listen<{ phase: string; checked?: number; total?: number | null }>("aster:music-reading", ({ payload }) => {
    if (payload.phase === "done") { reading?.finish(); reading = undefined; return; }
    reading ??= trackActivityTransfer({ id: "cache:music-library", kind: "cache", state: "running", icon: "rescan",
      title: t("Scanning music…"), open: () => set({ view: "music", detailsId: null }) });
    const checked = payload.checked ?? 0;
    if (payload.phase === "tags") reading.update({ state: "processing", secondary: undefined, progress: activityProgress(checked, payload.total, "items") });
    else reading.update({ secondary: checked ? t("Audio files found: {n}", { n: checked }) : undefined });
  }, { target: "main" }).catch(() => undefined);

  // Andrea, 22 Dec: the artists' pictures are looked up by Aster itself, and the activity menu shows it.
  // Libraries imported before 1.1.0 get one search for what they miss, once: the mark below is written when
  // that search has run to its end, so closing Aster halfway only puts it off to the next start.
  const SEARCHED = "aster.music.artistImages.1.1.0.names";
  let pictures: ReturnType<typeof trackActivityTransfer> | undefined;
  let most = 0;
  let firstSearch: "no" | "asked" | "running" = "no";
  const searched = () => { try { localStorage.setItem(SEARCHED, "1"); } catch { /* storage unavailable */ } };
  void listen<{ left?: number }>("aster:music-artist-images", ({ payload }) => {
    const left = payload.left ?? 0;
    if (left <= 0) {
      pictures?.finish();
      pictures = undefined;
      most = 0;
      if (firstSearch === "running") { firstSearch = "no"; searched(); api.log("info", "music: the one search for missing artist pictures of 1.1.0 is done"); }
      return;
    }
    if (firstSearch === "asked") firstSearch = "running";
    most = Math.max(most, left);
    pictures ??= trackActivityTransfer({ id: "cache:music-artist-images", kind: "cache", state: "running", icon: "rescan",
      title: t("Download missing artist images"), open: () => set({ view: "music", detailsId: null }) });
    pictures.update({ state: "processing", secondary: t("Artist portraits {checked} / {total}", { checked: most - left, total: most }),
      progress: activityProgress(most - left, most, "items") });
  }, { target: "main" }).catch(() => undefined);
  window.setTimeout(() => {
    let done = false;
    try { done = localStorage.getItem(SEARCHED) !== null; } catch { done = true; }
    if (done) return;
    const prefs = get().settings?.aster;
    const paths = [...new Set([prefs?.musicFolder, ...(prefs?.musicFolders ?? []).map((folder) => folder.path)]
      .map((path) => path?.trim()).filter((path): path is string => !!path))];
    if (!paths.length) { searched(); return; }
    api.log("info", `music: the one search for missing artist pictures of 1.1.0 starts, ${paths.length} folders`);
    firstSearch = "asked";
    void (async () => {
      const { musicLibrary } = await import("./asterApi");
      for (const path of paths) await musicLibrary(path, true, undefined, true, false, true).catch(() => []);
      // Nothing was missing: no search ran, and there is none to wait for.
      window.setTimeout(() => { if (firstSearch === "asked") { firstSearch = "no"; searched(); } }, 5000);
    })();
  }, 45_000);
}
