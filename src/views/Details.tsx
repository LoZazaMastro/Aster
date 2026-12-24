import { howLongToBeatIcon, PlaytimeDialog, PlaytimeLabel, usePlaytime } from "../components/Playtime";
import { ScrollingDescription } from "../components/ScrollingDescription";
import { isEmulatedGame } from "./libraryView";
import { CancelIcon } from "../components/ShortcutGlyph";
import { activityOrigin, type ActivityOrigin } from "../activityFlights";
import { AnimatePresence, motion, useIsPresent, usePresence, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, isTauri, toSrc } from "../api";
import { invoke } from "@tauri-apps/api/core";
import { artEdge } from "../artLoader";
import { YouTubeTrailerViewer } from "../components/YouTubeTrailerViewer";
import { youtubeVideoId } from "../gameMedia";
import { patchAster } from "../aster";
import { EditionPicker, type PickerUse } from "../components/EditionPicker";
import { FolderPicker } from "../components/FolderPicker";
import { installGameDlc, prefetchGameExtras, useGameDlcs, type GameDlc } from "../gameLanguages";
import { BAG_ICON, DOWNLOAD, MOVE_ICON, SourceIcon, useFaceLabels } from "../components/Glyph";
import { cancelGameMove, useGameMove } from "../gameMove";
import { useCountdown } from "../countdown";
import { GameName } from "../components/GameName";
import { GamePassMark } from "../components/GamePassMark";
import { useHints } from "../components/Hints";
import { pcCoverSources } from "../components/Cover";
import { isUninstalledGog, useGogCover } from "../gogCover";
import { Img } from "../components/Img";
import { achievementSource } from "../achievementLinks";
import { canStopLauncherWait, externalInstall, openInstallClient } from "../storeInstall";
import { AchievementsStat, InstallStat, Stat } from "../components/Stat";
import { AchievementList, TROPHY } from "../components/AchievementList";
import { mergeGameMetadata } from "../components/GameMetadataEditor";
import { useDetailsThemeCover } from "../components/GameTheme";
import { TrailerSurface } from "../components/TrailerSurface";
import { PackagePicker } from "../components/PackagePicker";
import { StoreInstallDialog } from "../components/StoreInstallDialog";
import { topActionScroll, useScrollFocus } from "../hooks";
import { errorText, locale, steamLanguage, t } from "../i18n";
import { Layer, navigationScrollBehavior, useInput } from "../input";
import { ease, spring, useScreenEntry } from "../motion";
import { SteamFamily, SteamFriends } from "../components/SteamFamily";
import { useSteamInstallCancel } from "../components/SteamInstallCancel";
import { gamePassPartner } from "../gamePassPartners";
import { askCancel, askStoreAccount, pauseSteamTransfer, resumeSteamTransfer, checkAccess, isPassTitle, closeGameDetails, closeRunning, gameById, installEdition, isCatalog, isStoreItem, launchFromDetails, openGameMenu, removeCustomGameFromAster, sourceLabel, startInstall, steamAchievementSession, toast, uninstall, useStore } from "../store";
import { watchTrailer } from "../trailer";
import { claimTrailerAudio } from "../gameThemePreviewAudio";
import { gameTrailers, preferredTrailer, trailerIdentity } from "../trailerPreference";
import { featureLabel } from "../featureLabel";
import { fetchGameInfo, markAchievementsAsked, readAchievementList, readSavedAchievements, rememberAchievements, useCachedGameInfo, type AchievementRead } from "../gameInfo";
import { startHandoff, takesHomeHandoff, TAG_STAGGER, type Handoff } from "../heroHandoff";
import { useLayoutChanges } from "../layoutChanges";
import type { BundleItem, Editions, Game, InstallProgress, Video } from "../types";
import { installBarPercent, installLabel, lastPlayed, placeholderHue, playedTime, size } from "../util";

interface Action {
  id: string;
  label: string;
  icon: React.ReactNode;
  primary?: boolean;
  /** Fills the button from the left, in percent. */
  progress?: number;
  /** Waiting for a second press. */
  armed?: boolean;
  /** Already at it: more presses do nothing. */
  busy?: boolean;
  run: () => void;
}

type Media = ({ kind: "video" } & Video) | { kind: "image"; url: string };
const mediaKey = (item: Media) => `${item.kind}:${item.kind === "video" ? trailerIdentity(item.url) : item.url}`;
const ignVideoUrl = /^https:\/\/(?:[a-z0-9-]+\.)*ign\.com\/videos\/[^?#]+\.mp4(?:\?[^#]*)?$/i;
type MediaViewer = {
  key: string;
  scope: string;
  cachedIgn?: { item: Extract<Media, { kind: "video" }>; index: number; request: number };
};
type MediaProgress = { _asterDetailsRequest?: number; _asterCachedIgnVideoRequest?: number };

function pinnedIgnVideo(viewer: MediaViewer | null, scope: string, request: number | undefined, showTrailers: boolean) {
  const cached = viewer?.cachedIgn;
  return showTrailers && viewer?.scope === scope && cached && (request === undefined || request === cached.request)
    ? cached : undefined;
}

let posterQueue: Promise<void> = Promise.resolve();

interface VideoPoster { path: string; canImprove: boolean }

function requestedPoster(id: string, video: string, language: string, cacheOnly: boolean, improve = false) {
  return invoke<VideoPoster | null>("game_video_poster", { id, video, language, cacheOnly, improve }).catch(() => null);
}

function ShotPicture({ item, gameId, title, present, focused, screenshot, fallbackTitle }: {
  item: Media; gameId: string; title: string; present: boolean; focused: boolean; screenshot?: string; fallbackTitle?: boolean;
}) {
  const [providerFailed, setProviderFailed] = useState(false);
  const [extracted, setExtracted] = useState<VideoPoster>();
  const [ready, setReady] = useState<string>();
  const [upgraded, setUpgraded] = useState<string>();
  const [upgradedReady, setUpgradedReady] = useState<string>();
  const frame = useRef<HTMLSpanElement>(null);
  const provider = item.kind === "image" ? item.url : item.thumb;
  const source = provider && !providerFailed ? provider : extracted?.path;
  const resolved = !!source && source === ready;
  const canExtract = item.kind === "video" && ignVideoUrl.test(item.url);
  const language = steamLanguage();
  useEffect(() => {
    const node = frame.current;
    if (!node || !present || !canExtract || !isTauri || item.kind !== "video" || source) return;
    let active = true;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      observer.disconnect();
      const readPoster = (cacheOnly: boolean) => requestedPoster(gameId, item.url, language, cacheOnly);
      void readPoster(true).then((cached) => {
        if (!active) return;
        if (cached) { setExtracted(cached); return; }
        posterQueue = posterQueue.then(async () => {
          if (!active) return;
          const path = await readPoster(false);
          if (active && path) setExtracted(path);
        });
      });
    });
    observer.observe(node);
    return () => { active = false; observer.disconnect(); };
  }, [gameId, item.kind, item.url, language, present, canExtract, source]);
  useEffect(() => {
    if (!present || !focused || !resolved || !extracted?.canImprove || source !== extracted.path) return;
    let active = true;
    const timer = window.setTimeout(() => {
      posterQueue = posterQueue.then(async () => {
        if (!active) return;
        const next = await requestedPoster(gameId, item.url, language, false, true);
        if (active && next && !next.canImprove && next.path !== extracted.path) setUpgraded(next.path);
      });
    }, 330);
    return () => { active = false; window.clearTimeout(timer); };
  }, [gameId, item.url, language, present, focused, resolved, extracted, source]);
  return (
    <span ref={frame} className="shot-picture" data-ready={resolved ? "" : undefined}
      data-poster-origin={resolved ? (source === extracted?.path ? "video" : "provider") : undefined}>
      {screenshot && <span className="shot-screenshot-fallback" aria-hidden="true">
        <Img srcs={[screenshot]} />
      </span>}
      {source && <img key={source} src={toSrc(source)} alt="" loading="lazy" draggable={false}
        onLoad={() => setReady(source)} onError={() => {
          if (source === extracted?.path) { setReady(undefined); return; }
          setProviderFailed(true);
        }} />}
      {upgraded && <img className="shot-picture-upgrade" src={toSrc(upgraded)} alt="" draggable={false}
        data-upgrade-ready={upgraded === upgradedReady ? "" : undefined}
        onLoad={() => setUpgradedReady(upgraded)} onError={() => { setUpgraded(undefined); setUpgradedReady(undefined); }} />}
      {fallbackTitle && <span className="shot-title" aria-hidden="true">{title}</span>}
    </span>
  );
}

const TRASH = <path d="M5 7h14M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3" />;

/** A trailer opened to watch: full size, with sound. */
function TrailerPlayer({ video, paused, onEnd }: { video: Video; paused: boolean; onEnd: () => void }) {
  const el = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    if (!el.current) return;
    useStore.setState({ watching: true });
    // Its sound only when no music is playing (Andrea: with music on, trailers stay silent); it goes silent
    // if music starts meanwhile. Until that is known it plays muted.
    const player = el.current;
    player.muted = true;
    const focus = claimTrailerAudio(() => { player.muted = true; focus.release(); });
    void focus.ready.then((ready) => { if (ready && focus.isCurrent()) player.muted = false; }, () => {});
    const stream = new AbortController();
    watchTrailer(el.current, video.url, Math.round(innerHeight * devicePixelRatio), stream.signal).catch((e) => {
      if (stream.signal.aborted) return;
      api.log("warn", `trailer ${video.url}: ${e}`);
      toast(t("This video couldn't be played"), "warn");
      onEnd();
    });
    return () => {
      stream.abort();
      focus.release();
      useStore.setState({ watching: false });
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [video.url]);
  const pausedNow = useRef(paused);
  pausedNow.current = paused;
  useEffect(() => {
    if (!el.current?.src) return;
    if (paused) el.current.pause();
    else el.current.play().catch(() => {});
  }, [paused]);
  // A pressed while the trailer was still loading paused nothing: it then started under the pause mark.
  return <TrailerSurface videoRef={el} playsInline poster={video.thumb ?? undefined} onEnded={onEnd}
    onPlaying={(event) => { if (pausedNow.current) event.currentTarget.pause(); }} />;
}

const OPEN_ICON = <path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />;

/** What the page knows about a Store game off the catalog: `found` is undefined while it asks, null if it can't install from here. */
interface StoreGame {
  found: Editions | null | undefined;
  owned: Record<string, boolean | null>;
  asking: boolean;
  onAccount: boolean;
  /** Every edition answered, and none is on the account. An unanswered one says nothing. */
  offAccount: boolean;
}

/** Any edition on the account means the game can install. The Store is asked one at a time. */
function useStoreGame(id: string | null): StoreGame {
  const [found, setFound] = useState<Editions | null | undefined>(undefined);
  const [owned, setOwned] = useState<Record<string, boolean | null>>({});
  useEffect(() => {
    setFound(undefined);
    setOwned({});
    if (!id) return;
    let live = true;
    api
      .xboxEditions(id, locale().toLowerCase())
      .then(async (list) => {
        if (!live) return;
        setFound(list);
        for (const edition of list?.editions ?? []) {
          const answer = await api.editionOnAccount(edition.id, edition.parts).catch(() => null);
          if (!live) return;
          setOwned((o) => ({ ...o, [edition.id]: answer }));
        }
      })
      .catch(() => live && setFound(null));
    return () => {
      live = false;
    };
  }, [id]);
  const editions = found?.editions ?? [];
  const onAccount = editions.some((e) => owned[e.id]);
  const offAccount = editions.length > 0 && editions.every((e) => owned[e.id] === false);
  return { found, owned, onAccount, offAccount, asking: id !== null && (found === undefined || (!onAccount && editions.some((e) => !(e.id in owned)))) };
}

/** A game's DLC in the shape of a Store game's editions, for the same list. */
function dlcEditions(game: Game, dlcs: GameDlc[]): Editions {
  return { game: game.id, pfn: "", title: game.name,
    editions: dlcs.map((dlc) => ({ id: dlc.id, title: dlc.title, price: null, was: null, currency: null, parts: [] })) };
}

/** Installed: nothing to do. On the account: it installs through the update queue (all the DLC the
 *  copy lacks at once). Not owned: its store page, where it is bought. */
function dlcChoice(game: Game, dlcs: GameDlc[]): PickerUse {
  const of = (id: string) => dlcs.find((dlc) => dlc.id === id);
  return {
    heading: t("DLC"),
    note: (edition) => {
      const dlc = of(edition.id);
      if (dlc?.installed) return t("Installed");
      if (dlc?.owned) return t("On your account");
      if (game.source === "xbox") return dlc?.owned === false ? t("Available in the Store") : "";
      if (!dlc?.storeUrl) return "";
      return game.source === "gog" ? t("Open {store}", { store: "GOG" }) : t("Available in the Store");
    },
    art: (edition) => of(edition.id)?.art,
    pick: (edition) => {
      const dlc = of(edition.id);
      if (!dlc || dlc.installed) return "edge";
      if (dlc.owned) {
        void installGameDlc(game, dlcs).catch((error) => toast(errorText(error), "warn", "installs", game.id));
        return;
      }
      if (game.source === "xbox") {
        void api.openXboxStore(dlc.id).catch((error) => toast(errorText(error), "warn"));
        return;
      }
      if (!dlc.storeUrl) return "edge";
      void api.openUrl(dlc.storeUrl).catch((error) => toast(errorText(error), "warn"));
    },
  };
}

/** Two editions stacked: distinct from the game options' lines. */
const EDITIONS_ICON = <><rect x="8" y="3.5" width="12.5" height="13" rx="2.4" /><path d="M5 7.5v10.6a2.4 2.4 0 0 0 2.4 2.4H16" /></>;
const PLAY_ICON = <path d="M8 5.5v13l10.5-6.5z" fill="currentColor" stroke="none" />;
const PAUSE_ICON = <path d="M7 5h3v14H7zM14 5h3v14h-3z" fill="currentColor" stroke="none" />;

/**
 * The page's buttons, and nothing else: Play or Install, Game options, Achievements when the game
 * has them, Editions when there's more than one, Uninstall when it's installed (added by the page).
 * Favourites, artwork, renaming and the theme live in Game options. Installing always says just
 * "Install": each store's client or Windows' Store installer does the rest.
 */
function actionsFor(game: Game, running: boolean, install: InstallProgress | undefined, offAccount: boolean, store: StoreGame, showEditions: () => void, beginInstall: (anyway?: boolean) => void, showAchievements: (() => void) | null, installOrigin: () => ActivityOrigin | undefined, pickProgram?: () => void): Action[] {
  // Aster does not sell Steam games and never sends the player to the Steam window for it: no «Buy»
  // button that could only answer with a notice. The page says so in a note under the buttons.
  if (isStoreItem(game) && game.source === "steam") return [];
  const close = () => closeGameDetails(false);
  // A Microsoft Store game with no edition on the account: its Store page sells it.
  if (!install && isStoreItem(game) && game.source === "xbox" && !game.installed && !store.asking && store.offAccount) {
    return [{
      id: "store",
      label: t("Buy"),
      primary: true,
      icon: BAG_ICON,
      run: () => void api.openXboxStore(game.id.replace("msstore:", "")).catch((e) => toast(errorText(e), "warn")),
    }];
  }
  if (install) {
    const bar: Action = { id: "play", label: installLabel(install), primary: true, progress: install.total > 0 || (game.managedInstall && install.percent > 0) ? installBarPercent(install) : undefined,
      // A download of Aster's own that a crash or a closed Aster interrupted goes on where it was.
      icon: DOWNLOAD, run: () => {
        if (canStopLauncherWait(game, install)) askCancel(game);
        else if (install.state === "paused" && game.managedInstall) void startInstall(game, true);
      } };
    if (install.state === "done") return [bar];
    const cancel: Action = { id: "cancel", label: t("Cancel"),
      busy: install.state === "canceling", icon: null, run: () => askCancel(game) };
    if (game.source === "steam") {
      if (!install.steamControls || (install.state !== "downloading" && install.state !== "paused")) return [bar];
      const paused = install.state === "paused";
      return [bar, { id: "steam", label: t(paused ? "Resume" : "Pause"), icon: paused ? PLAY_ICON : PAUSE_ICON,
        run: () => paused ? resumeSteamTransfer(game.id) : pauseSteamTransfer(game.id) }];
    }
    if (!game.managedInstall && externalInstall(game.source)) return [bar, { id: "client", label: t("Open {store}", { store: sourceLabel(game) }),
      icon: OPEN_ICON, run: () => void openInstallClient(game.id).catch((error) => toast(errorText(error), "warn")) }];
    // Everything is downloaded but the store's program isn't in it: the player points at the right one.
    if (pickProgram && game.managedInstall && install.state === "paused" && install.errorCode === "store.program_missing") {
      return [bar, { id: "program", label: t("Choose the program"), icon: OPEN_ICON, run: pickProgram }, cancel];
    }
    return [bar, cancel];
  }
  if (game.source === "steam" && game.steamLicenseRevoked && !running) {
    return [{ id: "play", label: t("License unavailable"), primary: true, busy: true, icon: BAG_ICON, run: () => {} }];
  }
  const play: Action = {
    id: "play",
    label: !game.installed ? t("Install") : running ? t("Resume") : t("Play"),
    primary: true,
    icon: game.installed ? PLAY_ICON : DOWNLOAD,
    run: () => {
      // A download from Aster or a store's client stays on this page, which follows it.
      void launchFromDetails(game, game.installed ? undefined : installOrigin());
      // Keep the actual page behind the travelling logo. The overlay releases it once opaque.
      if (game.installed && useStore.getState().launching?.transition) return;
      if (game.installed || (!game.managedInstall && game.source !== "steam" && !externalInstall(game.source) && !isCatalog(game))) close();
    },
  };
  const list: Action[] = [play];
  if (isCatalog(game)) {
    // Publisher-managed games bypass the Windows package picker.
    if (!game.tags?.includes("external")) list[0] = { ...play, run: () => beginInstall(offAccount) };
    // Andrea, 14 Dec: a game on Game Pass says «Installa con Game Pass» first, then «Acquista».
    if (!game.installed) {
      list[0] = { ...list[0], label: t("Install with Game Pass") };
      list.push({ id: "store", label: t("Buy"), icon: BAG_ICON,
        run: () => void api.openXboxStore(game.id.replace("gamepass:", "")).catch((e) => toast(errorText(e), "warn")) });
    }
  } else if (game.source === "xbox" && !game.installed) {
    // The Store's editions: the one on the account installs (Game Pass included).
    const found = store.found;
    list[0] = {
      ...play,
      busy: found === undefined,
      run: () => {
        if (found) return installEdition(game, found);
        if (found === null) void (isStoreItem(game) ? api.openXboxStore(game.id.replace("msstore:", "")) : api.launchGame(game.id)).catch((e) => toast(errorText(e), "warn"));
      },
    };
    if ((found?.editions.length ?? 0) > 1) list.push({ id: "editions", label: t("Editions"), icon: EDITIONS_ICON, run: showEditions });
  }
  if (showAchievements) {
    list.push({ id: "achievements", label: t("Achievements"), icon: TROPHY, run: showAchievements });
  }
  if (game.source === "custom") {
    // A game added by hand has nothing to uninstall: it leaves Aster instead.
    list.push({
      id: "remove",
      // Andrea, 10 Dec: always «Remove», and it takes a second press like Uninstall (the page adds that).
      label: t("Remove"),
      icon: TRASH,
      run: async () => {
        close();
        try {
          await removeCustomGameFromAster(game.id);
          toast(t("Removed {name} from Aster", { name: game.name }));
        } catch (error) {
          toast(errorText(error), "warn");
        }
      },
    });
  }
  return list;
}



// Preserve the focused button until removal completes.
function holdPlayWhileUninstalling(actions: Action[], uninstalling: boolean) {
  const play = uninstalling ? actions.findIndex((action) => action.id === "play") : -1;
  if (play >= 0) actions[play] = { ...actions[play], busy: true, run: () => {} };
}

export function Details() {
  const faceLabel = useFaceLabels();
  // While the page fades out (B), it keeps showing the game it was opened on: never a cut.
  const present = useIsPresent();
  const storeDetailsId = useStore((s) => s.detailsId);
  const lastDetailsId = useRef(storeDetailsId);
  if (storeDetailsId) lastDetailsId.current = storeDetailsId;
  const detailsId = storeDetailsId ?? (present ? null : lastDetailsId.current);
  const games = useStore((s) => s.games);
  // Andrea, 14 Dec: «Togli l'opzione "Mostra la copertina nei dettagli del gioco"»: the cover is never shown here.
  const showCover = false;
  const showTrailers = useStore((s) => s.settings?.aster?.showDetailsTrailer !== false);
  const squareCover = useStore((s) => s.settings?.aster?.gameCoverShape === "square" && s.view !== "steam" && s.view !== "xboxstore" && s.view !== "gamepass");
  const running = useStore((s) => s.running);
  const closing = useStore((s) => !!s.detailsId && s.closing.includes(s.detailsId));
  const failedEmulator = useStore((s) => !!s.detailsId && s.failedEmulatorIds.includes(s.detailsId));
  const libraryGame = detailsId ? games.find((entry) => entry.id === detailsId) : undefined;
  const game = libraryGame ?? (detailsId ? gameById(detailsId) : null);
  const open = !!game && present;
  // Andrea, 24 Dec: after uninstalling The Saboteur the page stayed open with nothing on it and no way out.
  // «Se uno disinstalla un gioco e poi vuole rimanere all'interno della pagina, sono fatti suoi»: the page is
  // never closed for what happened to the game. Only a page left without a single command (not even Play)
  // for a second and a half closes, since nothing on it could.
  useEffect(() => {
    if (!storeDetailsId) return;
    let empty = 0;
    const timer = window.setInterval(() => {
      if (useStore.getState().detailsId !== storeDetailsId) return;
      empty = actionList.current?.isConnected && actionList.current.childElementCount > 0 ? 0 : empty + 1;
      if (empty < 3) return;
      window.clearInterval(timer);
      api.log("warn", `[ui] details page: no command on the page of ${storeDetailsId} for 1.5 s (game known: ${!!gameById(storeDetailsId)}), the page closes`);
      closeGameDetails();
    }, 500);
    return () => window.clearInterval(timer);
  }, [storeDetailsId]);
  const gogPortrait = useGogCover(game, { enabled: open && showCover && !squareCover, edge: artEdge.large() });
  const [, safeToRemove] = usePresence();
  const removeNow = useRef(safeToRemove);
  removeNow.current = safeToRemove;

  // Opened from the Home's hero: its store line, logo and stats move here instead of fading in.
  const [shared] = useState(() => storeDetailsId ? { id: storeDetailsId, ...takesHomeHandoff(storeDetailsId) } : null);
  const sharing = !!shared && "logo" in shared && game?.id === shared.id;
  const handoff = useRef<Handoff | null>(null);

  const associationRevision = useStore((state) => detailsId ? state.gameAssociationRevisions[detailsId] ?? 0 : 0);
  const original = useCachedGameInfo(detailsId);
  const metadata = useStore((s) => detailsId ? s.settings?.aster?.gameMetadata?.[detailsId] : undefined);
  const info = mergeGameMetadata(original ?? null, metadata);
  const trailerPreference = useStore((s) => detailsId ? s.settings?.aster?.preferredGameTrailers?.[detailsId] : undefined);
  const mediaScope = JSON.stringify([detailsId, game?.catalogEditionId, associationRevision, locale()]);
  const mediaProgress = original as MediaProgress | undefined;
  const [zone, setZone] = useState<"actions" | "reading" | "shots">("actions");
  const [ai, setAi] = useState(0);
  const [actionId, setActionId] = useState<string>();
  const [actionLayout, refreshActionLayout] = useState(0);
  const [shotId, setShotId] = useState<string | null>(null);
  const lastShot = useRef<{ key: string | null; index: number; scope: string } | undefined>(undefined);
  const lastShotFocus = useRef<{ node: HTMLButtonElement; scope: string } | undefined>(undefined);
  const [viewer, setViewer] = useState<MediaViewer | null>(null);
  const [viewerIdle, setViewerIdle] = useState(false);
  const viewerTimeout = useRef<number | undefined>(undefined);
  const showViewerControls = useCallback(() => {
    window.clearTimeout(viewerTimeout.current);
    setViewerIdle(false);
    viewerTimeout.current = window.setTimeout(() => setViewerIdle(true), 2000);
  }, []);
  useEffect(() => {
    if (viewer === null) return;
    showViewerControls();
    const events = ["pointermove", "pointerdown", "wheel", "keydown"] as const;
    for (const event of events) window.addEventListener(event, showViewerControls, true);
    return () => {
      window.clearTimeout(viewerTimeout.current);
      for (const event of events) window.removeEventListener(event, showViewerControls, true);
    };
  }, [viewer, showViewerControls]);
  const playtime = usePlaytime(game?.name, info?.releaseDate);
  const [playtimeHovered, setPlaytimeHovered] = useState(false);
  const [showPlaytime, setPlaytimeOpen] = useState(false);
  const playtimeOpen = showPlaytime && playtime.length > 0;
  const [achievements, setAchievements] = useState(false);
  const [achRevision, refreshAchievements] = useState(0);
  const accounts = useStore((state) => state.accounts);
  const steamSession = useStore(() => game?.source === "steam" ? steamAchievementSession() : undefined);
  const [achievementResult, setAchievementResult] = useState<{
    id: string;
    revision: number;
    steamSession: typeof steamSession;
    value: AchievementRead;
  } | null>(null);
  const achRead = achievementResult?.id === detailsId && achievementResult.revision === associationRevision
    && achievementResult.steamSession === steamSession ? achievementResult.value : null;
  const [armed, setArmed] = useState(false);
  const [paused, setPaused] = useState(false);
  const [choosing, setChoosing] = useState<{ items: BundleItem[]; anyway: boolean } | null>(null);
  // The folder of a finished download whose program the player is picking.
  const [programFolder, setProgramFolder] = useState<string | null>(null);
  const uninstalling = useStore((s) => !!detailsId && s.uninstalling.includes(detailsId));
  const offAccount = useStore((s) => detailsId !== null && s.access[detailsId] === false);
  const [pickingEdition, setPickingEdition] = useState(false);
  // A GOG or Steam game's DLC, in the same list as a Store game's editions (Andrea, 21 Dec).
  const gameDlcs = useGameDlcs(game);
  const [pickingDlc, setPickingDlc] = useState(false);
  // Its languages too, so the game's Properties have them ready.
  useEffect(() => { prefetchGameExtras(game); }, [game?.id, game?.installed]); // eslint-disable-line react-hooks/exhaustive-deps
  const passTitle = useStore(() => !!game && isPassTitle(game));
  const askingInstall = useStore((s) => s.installAsk?.id === detailsId ? s.installAsk : null);
  const storeGame = useStoreGame(game && game.source === "xbox" && !game.installed && !isCatalog(game) && !game.tags?.includes("external") ? game.id : null);
  const install = useStore((s) => (detailsId ? s.installs[detailsId] : undefined));
  const move = useGameMove(detailsId);
  useCountdown(install?.phase === "retrying" ? install.retryAt : undefined);
  const steamCancel = useSteamInstallCancel(open ? game : null, install);
  const supportsAchievements = game && !isCatalog(game) && !isStoreItem(game) && achievementSource(game);
  const hasAchievements = !!supportsAchievements && (achRead?.list?.length ?? game?.achievements?.total ?? 0) > 0;
  const canLoadAchievements = !!(game && supportsAchievements && ((game.achievements?.total ?? 0) > 0 ||
    (game.source === "steam" ? accounts?.steam.connected : game.source === "xbox" ? accounts?.xboxGamertag : true)));

  const shots = useRef<HTMLDivElement>(null);
  const [shotEdges, setShotEdges] = useState({ before: false, after: false });
  const updateShotEdges = (rail: HTMLDivElement) => {
    const before = rail.scrollLeft > 1;
    const after = rail.scrollLeft < rail.scrollWidth - rail.clientWidth - 1;
    setShotEdges((old) => old.before === before && old.after === after ? old : { before, after });
  };
  const page = useRef<HTMLDivElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const eyebrow = useRef<HTMLDivElement>(null);
  const statsRow = useRef<HTMLDivElement>(null);
  const storeRow = useRef<HTMLDivElement>(null);
  const actionList = useRef<HTMLDivElement>(null);
  const wasFullscreen = useRef(false);
  const reducedMotion = useReducedMotion();

  useEffect(() => {
    page.current?.scrollTo({ top: 0, behavior: "instant" });
    // The matching cached page is already shown. Refresh it for the currently saved association.
    setZone("actions");
    setAi(0);
    setActionId(undefined);
    setShotId(null);
    setViewer(null);
    setAchievements(false);
    setPlaytimeHovered(false);
    setPlaytimeOpen(false);
    setAchievementResult(null);
    setArmed(false);
    setPaused(false);
    setChoosing(null);
    setPickingEdition(false);
    setPickingDlc(false);
    if (!detailsId) return;
    void fetchGameInfo(detailsId, 30_000).catch(() => {});
    const opened = gameById(detailsId);
    if (opened && isCatalog(opened) && !opened.tags?.includes("external")) checkAccess(opened);
  }, [detailsId, game?.catalogEditionId, associationRevision]);

  const allowPublicCatalog = game?.source === "epic";
  useEffect(() => {
    if (!detailsId || !game || !canLoadAchievements) return;
    if (steamSession !== undefined && steamSession !== steamAchievementSession()) return;
    let live = true;
    markAchievementsAsked(detailsId, steamSession);
    // The list kept from the last read shows at once; Steam's own answer replaces it when it comes.
    void readSavedAchievements(detailsId, game.source).then((list) => {
      if (!live || !list || (steamSession !== undefined && steamSession !== steamAchievementSession())) return;
      setAchievementResult((previous) => {
        const same = previous?.id === detailsId && previous.steamSession === steamSession && previous.revision === associationRevision;
        if (same && previous.value.list !== null) return previous;
        return { id: detailsId, revision: associationRevision, steamSession,
          value: { list, error: same ? previous.value.error : null, catalogOnly: false } };
      });
    });
    void readAchievementList(detailsId, game.source, allowPublicCatalog, achievements).then((result) => {
      if (!live || (steamSession !== undefined && steamSession !== steamAchievementSession())) return;
      setAchievementResult((previous) => {
        const keep = result.list === null && previous?.id === detailsId
          && previous.steamSession === steamSession && previous.revision === associationRevision && previous.value.list !== null;
        return { id: detailsId, revision: associationRevision, steamSession, value: keep ? { ...previous.value, error: result.error } : result };
      });
      if (result.list && !result.catalogOnly) rememberAchievements(detailsId, result.list);
    });
    return () => { live = false; };
  }, [detailsId, game?.source, canLoadAchievements, allowPublicCatalog, achievements, achRevision, associationRevision, steamSession]);


  const installOrigin = () => activityOrigin(actionList.current?.querySelector(".btn-play"));
  // A bundle with parts to leave out asks first.
  const beginInstall = async (anyway = false) => {
    if (!game || askStoreAccount(game)) return;
    const origin = installOrigin();
    const details = info ?? (await api.getDetails(game.id).catch(() => null));
    if (useStore.getState().detailsId !== game.id) return;
    if (details?.items?.length) setChoosing({ items: details.items, anyway });
    else if (game.source === "xbox") useStore.setState({ installAsk: { id: game.id, anyway } });
    else startInstall(game, anyway, undefined, undefined, origin);
  };
  // A game moving to another folder shows «Moving…» filling up, with the X beside it, as a download does.
  const actions: Action[] = game && move ? [
    { id: "play", label: move.label, primary: true, progress: move.percent, icon: MOVE_ICON, run: () => {} },
    { id: "cancel", label: t("Cancel"), busy: move.stopping, icon: null, run: () => cancelGameMove(game.id) },
  ] : game ? actionsFor(game, running.some((r) => r.id === game.id), install, offAccount, storeGame, () => setPickingEdition(true), beginInstall, hasAchievements ? () => setAchievements(true) : null, installOrigin, () => {
      void api.installProgramFolder(game.id).then((folder) => {
        if (folder) setProgramFolder(folder); else void startInstall(game, true);
      }).catch((error) => toast(errorText(error), "warn", "installs", game.id));
    })
    .filter(({ id }) => !failedEmulator || id !== "play") : [];
  holdPlayWhileUninstalling(actions, uninstalling);
  if (steamCancel.ask) actions.push({ id: "cancel", label: t("Cancel download"), icon: null, run: steamCancel.ask });
  // A running game closes from its own page; uninstalling waits until it's closed.
  if (game?.installed && (failedEmulator || running.some((r) => r.id === game.id))) {
    actions.splice(failedEmulator ? 0 : 1, 0, {
      id: "quit",
      primary: failedEmulator,
      label: closing ? t("Closing…") : armed ? t("Press {button} again", { button: faceLabel("a") })
        : failedEmulator ? t("Close emulator") : t("Close game"),
      icon: <path d="M6 6l12 12M18 6 6 18" />,
      armed: armed && !closing,
      busy: closing,
      run: () => {
        if (closing) return;
        if (!armed) return setArmed(true);
        setArmed(false);
        closeRunning(game.id);
      },
    });
  }
  if (game?.installed && !move && !(game.source === "steam" && install) && (game.managedInstall || game.source === "xbox" || game.source === "steam" || ["itch", "battlenet", "gog", "ea", "ubisoft"].includes(game.source)) && !running.some((r) => r.id === game.id)) {
    actions.push({
      id: "uninstall",
      label: uninstalling ? t("Uninstalling…") : armed ? t("Press {button} again", { button: faceLabel("a") }) : t("Uninstall"),
      icon: TRASH,
      armed,
      run: () => {
        if (uninstalling) return;
        if (!armed) return setArmed(true);
        setArmed(false);
        uninstall(game);
      },
    });
  }
  // Andrea, 10 Dec: removing a local game or a ROM from Aster takes a second press, as Uninstall does.
  const removeAt = actions.findIndex((action) => action.id === "remove");
  if (removeAt >= 0) {
    const remove = actions[removeAt];
    actions[removeAt] = { ...remove, armed,
      label: armed ? t("Press {button} again", { button: faceLabel("a") }) : remove.label,
      run: () => { if (!armed) return setArmed(true); setArmed(false); return remove.run(); } };
  }
  // Order: Play/Install (Close game while it runs), Achievements, HowLongToBeat, Game options, Editions, Uninstall.
  if (game) {
    const after = actions.findIndex((action) => action.id === "achievements");
    const at = after >= 0 ? after + 1 : actions.findIndex((action) => action.id === "quit") + 1 || 1;
    actions.splice(at, 0, { id: "options", label: t("Game options"), icon: <path d="M5 7h14M5 12h14M5 17h14" />, run: () => openGameMenu(game) });
    if (playtime.length) actions.splice(at, 0, {
      id: "hltb", icon: howLongToBeatIcon, run: () => setPlaytimeOpen(true),
      label: ["HowLongToBeat", ...playtime.map(row => row.label + " " + row.duration)].join(", "),
    });
    const editions = actions.findIndex((action) => action.id === "editions");
    const options = actions.findIndex((action) => action.id === "options");
    if (editions >= 0 && editions < options) actions.splice(options, 0, ...actions.splice(editions, 1));
    // DLC where Editions would be: after Game options.
    if (gameDlcs.length && !install && !move) {
      actions.splice(actions.findIndex((action) => action.id === "options") + 1, 0,
        { id: "dlc", label: t("DLC"), icon: EDITIONS_ICON, run: () => setPickingDlc(true) });
    }
  }
  // The focus follows the action, not its place: when the game starts or stops, the list changes («Close
  // game» comes and goes) and the same place could hold «Uninstall». An action that disappears hands the
  // focus back to the first one, never to its neighbour.
  const byId = actionId ? actions.findIndex((action) => action.id === actionId) : -1;
  const actionIndex = byId >= 0 ? byId : actionId ? 0 : Math.min(ai, Math.max(0, actions.length - 1));
  const focusAction = (n: number) => { setAi(n); setActionId(actions[n]?.id); };
  useEffect(() => { if (actionId && byId < 0) { setArmed(false); setActionId(undefined); setAi(0); } }, [actionId, byId]);
  const focusedAction = zone === "actions" ? actionIndex : null;
  useLayoutEffect(() => {
    const rail = actionList.current;
    if (!rail) return;
    const measure = () => {
      const last = rail.lastElementChild as HTMLElement | null;
      if (last) rail.toggleAttribute("data-scrollable", last.offsetLeft + last.offsetWidth > rail.clientWidth);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(rail);
    for (const button of rail.children) observer.observe(button);
    return () => observer.disconnect();
  }, [detailsId, actions.map(action => action.id).join("|")]);
  useScrollFocus(actionList, [detailsId, focusedAction, actions.length, actionLayout].join(":"), { axis: "x", enabled: focusedAction !== null });
  const videos = showTrailers ? gameTrailers(info, trailerPreference) : [];
  const screenshots = info?.screenshots ?? [];
  const media: Media[] = [...videos.map((v) => ({ kind: "video" as const, ...v })), ...screenshots.map((url) => ({ kind: "image" as const, url }))];
  const shotIndex = shotId === null ? -1 : media.findIndex((item) => mediaKey(item) === shotId);
  const previousShot = lastShot.current;
  const si = shotIndex >= 0 ? shotIndex
    : shotId !== null && previousShot?.scope === mediaScope && previousShot.key === shotId
      ? Math.min(previousShot.index, Math.max(0, media.length - 1)) : 0;
  const selectedShotKey = media[si] ? mediaKey(media[si]) : null;
  const viewerIndex = viewer?.scope === mediaScope ? media.findIndex((item) => mediaKey(item) === viewer.key) : -1;
  // An IGN video already opened from disk can finish even if the live catalog chooses another source.
  const viewerPreview = pinnedIgnVideo(viewer, mediaScope, mediaProgress?._asterDetailsRequest, showTrailers);
  const viewing = viewerPreview?.item ?? media[viewerIndex];
  useScrollFocus(shots, `${zone}:${si}:${selectedShotKey ?? ""}:${media.length}`, { axis: "x", enabled: zone === "shots" });
  const hasViewing = !!viewing;
  useEffect(() => {
    if (viewer !== null && !hasViewing) setViewer(null);
  }, [viewer, hasViewing]);
  useLayoutEffect(() => {
    lastShot.current = { key: selectedShotKey, index: si, scope: mediaScope };
    if (zone !== "shots" || shotId === null || selectedShotKey === shotId) return;
    setShotId(selectedShotKey);
    if (!selectedShotKey) setZone("actions");
  }, [mediaScope, selectedShotKey, shotId, si, zone]);
  const fullscreenOverlay = achievements || hasViewing;
  // Andrea, 10 Dec: the game's theme keeps playing over its pictures; only a video, which has its own sound, stops it.
  // Andrea, 11 Dec (E70): the game's theme goes on while its achievements are open over the page.
  useDetailsThemeCover(detailsId, viewing?.kind === "video" || !!choosing || pickingEdition || pickingDlc || uninstalling || !!askingInstall);
  useScreenEntry(fullscreenOverlay || choosing || pickingEdition || pickingDlc ? null : game?.id ?? null, page);
  useLayoutEffect(() => {
    const closed = wasFullscreen.current && !fullscreenOverlay;
    wasFullscreen.current = fullscreenOverlay;
    const active = document.activeElement;
    const reader = reducedMotion ? page.current?.querySelector<HTMLElement>(".details-description-viewport") : null;
    const previousFocus = lastShotFocus.current;
    const replacedShot = previousFocus?.scope === mediaScope && !previousFocus.node.isConnected && active === document.body;
    if (previousFocus && !previousFocus.node.isConnected) lastShotFocus.current = undefined;
    const ownsFocus = replacedShot || actionList.current?.contains(active) || shots.current?.contains(active) || reader === active;
    if (fullscreenOverlay || (!closed && !ownsFocus)) return;
    const rail = zone === "actions" ? actionList.current : zone === "shots" ? shots.current : null;
    const selected = zone === "reading" ? reader : rail?.querySelector<HTMLButtonElement>("button.is-focused");
    if (selected && active !== selected) selected.focus({ preventScroll: true });
    else if (!selected && ownsFocus && active instanceof HTMLElement) active.blur();
  }, [fullscreenOverlay, zone, focusedAction, si, selectedShotKey, mediaScope, reducedMotion]);
  const activeTrailer = preferredTrailer(info, trailerPreference);
  const activeTrailerId = activeTrailer ? trailerIdentity(activeTrailer) : null;
  const focusedMedia = zone === "shots" ? media[si] : undefined;
  const trailerCandidate = focusedMedia?.kind === "video" ? focusedMedia : undefined;

  function movePage(direction: -1 | 1) {
    const box = page.current;
    if (!box) return "edge";
    const height = box.clientHeight;
    const at = box.scrollTop;
    const end = Math.max(0, box.scrollHeight - height);
    // With reduced motion the description can be read in its own viewport without moving the page.
    const text = reducedMotion && box.querySelector<HTMLDivElement>(".details-description-viewport");
    if (text && text.scrollHeight - text.clientHeight > 1) {
      if (zone === "actions" && direction > 0) {
        text.scrollTop = 0;
        text.focus({ preventScroll: true });
        return setZone("reading");
      }
      if (zone === "reading") {
        const last = text.scrollHeight - text.clientHeight;
        const next = Math.min(last, Math.max(0, text.scrollTop + direction * text.clientHeight * .8));
        if (Math.abs(text.scrollTop - next) >= 1) { text.scrollTop = next; return; }
        if (direction < 0) return setZone("actions");
      }
    }
    const target = Math.round(Math.min(end, Math.max(0, at + direction * height * .54)));
    const viewport = box.getBoundingClientRect();
    const safeTop = viewport.top + height * .15;
    const safeBottom = viewport.bottom - height * .06;
    const inView = (element: HTMLElement | null) => {
      const rect = element?.getBoundingClientRect();
      return !!rect && rect.top + at - target >= safeTop && rect.bottom + at - target <= safeBottom;
    };
    const actionsVisible = inView(actionList.current);
    const shotsVisible = inView(shots.current);
    const next = direction > 0
      ? shotsVisible ? "shots" : actionsVisible && zone === "actions" ? "actions" : "reading"
      : actionsVisible ? "actions" : shotsVisible && zone === "shots" ? "shots" : "reading";
    if (Math.abs(at - target) < 1 && next === zone) return "edge";
    setZone(next);
    const destination = direction < 0 && next === "actions" ? 0 : target;
    if (Math.abs(at - destination) >= 1) box.scrollTo({ top: destination, behavior: navigationScrollBehavior(!!reducedMotion) });
  }

  useEffect(() => {
    if (showTrailers) return;
    setViewer(null);
    setShotId(null);
    setZone("actions");
  }, [showTrailers]);

  useEffect(() => {
    const rail = shots.current;
    if (!rail) return;
    const observer = new ResizeObserver(() => updateShotEdges(rail));
    observer.observe(rail);
    updateShotEdges(rail);
    return () => observer.disconnect();
  }, [detailsId, media.length]);

  const chooseTrailer = (video: Video) => {
    if (!game) return;
    const id = trailerIdentity(video.url);
    const previous = useStore.getState().settings;
    const saved = previous?.aster?.preferredGameTrailers;
    if (saved?.[game.id] === id) return;
    const pending = patchAster({ preferredGameTrailers: { ...saved, [game.id]: id } });
    const attempted = useStore.getState().settings;
    void pending.catch((error) => {
      if (useStore.getState().settings === attempted) useStore.setState({ settings: previous });
      toast(errorText(error), "warn");
    });
  };
  const view = (n: number) => {
    // A YouTube trailer plays in this viewer too, not on the YouTube site (Andrea, E16).
    const item = media[n];
    if (!item) return "edge";
    const request = mediaProgress?._asterDetailsRequest;
    const cachedIgn = item.kind === "video" && request && mediaProgress?._asterCachedIgnVideoRequest === request
      && !item.url.includes("?") && ignVideoUrl.test(item.url)
      ? { item, index: n, request } : undefined;
    setPaused(false);
    setViewer({ key: mediaKey(item), scope: mediaScope, cachedIgn });
  };
  const close = () => closeGameDetails();

  useInput(
    (a) => {
      if (playtimeHovered) setPlaytimeHovered(false);
      if (viewing) {
        showViewerControls();
        const step = (d: number) => viewerIndex >= 0 ? view(viewerIndex + d)
          : view(Math.min(viewerPreview?.index ?? 0, media.length) + (d < 0 ? -1 : 0));
        if (a === "left") return step(-1);
        if (a === "right") return step(1);
        if (a === "a" && viewing?.kind === "video" && !youtubeVideoId(viewing.url)) return setPaused(!paused);
        if (a === "b" || a === "a") return setViewer(null);
        return "silent";
      }
      if (a !== "a") setArmed(false);
      switch (a) {
        case "b":
          return close();
        case "left":
          if (zone === "actions") return actionIndex > 0 ? focusAction(actionIndex - 1) : "edge";
          return zone === "shots" && si > 0 ? setShotId(mediaKey(media[si - 1])) : "edge";
        case "right":
          if (zone === "actions") return actionIndex < actions.length - 1 ? focusAction(actionIndex + 1) : "edge";
          return zone === "shots" && si < media.length - 1 ? setShotId(mediaKey(media[si + 1])) : "edge";
        case "down":
          return movePage(1);
        case "up":
          return movePage(-1);
        case "a":
          if (zone === "shots") return view(si);
          if (zone === "reading") return "silent";
          actions[actionIndex]?.run();
          return actions[actionIndex]?.id === "play" ? "silent" : undefined;
        case "menu":
          return game ? openGameMenu(game) : "edge";
        case "y":
          return trailerCandidate ? chooseTrailer(trailerCandidate) : "edge";
        case "x":
        case "lt":
        case "rt":
          return "silent";
        default:
          return false;
      }
    },
    Layer.page,
    open && !playtimeOpen,
  );
  useHints(
    // Left alone, the viewer fades the whole bar out (styles.css) instead of dropping only its own hints.
    viewing?.kind === "video"
      ? [["dpad", "Browse"], ["a", paused ? "Resume" : "Pause"], ["b", "Back"]]
      : viewing
      ? [["dpad", "Browse"], ["b", "Back"]]
      : zone === "shots"
        ? trailerCandidate ? [["a", "View"], ["y", "Set as primary trailer"], ["b", "Back"]] : [["a", "View"], ["b", "Back"]]
        : zone === "reading"
          ? [["b", "Back"]]
        : armed
          ? [["a", "Confirm"], ["b", "Back"]]
          : game && (isCatalog(game) || isStoreItem(game))
          ? [["a", "Select"], ["b", "Back"]]
          : [["a", "Select"], ["menu", "Game options"], ["b", "Back"]],
    Layer.page,
    open,
    undefined,
    viewing ? (viewerIdle ? "idle" : "shown") : undefined,
  );

  // Before the first paint: the Home's elements are taken over where they stand.
  useLayoutEffect(() => {
    if (!sharing || !shared || !body.current) return;
    const started = startHandoff(shared.id, body.current);
    handoff.current = started;
    return () => {
      started?.dispose();
      if (handoff.current === started) handoff.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  // Back to the Home: they glide back to its hero, where its own take over again.
  const backHome = useRef<boolean | null>(null);
  if (present) backHome.current = null;
  else if (backHome.current === null) {
    const state = useStore.getState();
    backHome.current = !state.launching && !!handoff.current && !reducedMotion && state.view === "home" && !state.overlay && !state.detailsId && game?.id === shared?.id;
  }
  const leavingFade = useRef<Animation | null>(null);
  const handoffTurn = useRef(0);
  const staying = useRef(present);
  staying.current = present;
  useLayoutEffect(() => {
    const turn = ++handoffTurn.current;
    if (present) {
      // Opened again while it was leaving: nothing of the way out may remain on the page that stays.
      handoff.current?.stay();
      leavingFade.current?.cancel();
      leavingFade.current = null;
      return;
    }
    const started = handoff.current;
    const done = () => { if (!staying.current && turn === handoffTurn.current) removeNow.current?.(); };
    if (backHome.current && started) {
      const back = started.back();
      if (back) return void back.then(done);
      // The Home's hero changed meanwhile: the page fades out as it always has.
      const root = page.current?.parentElement;
      if (root) {
        leavingFade.current = root.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 260, easing: "cubic-bezier(.4,0,1,1)", fill: "forwards" });
        return void leavingFade.current.finished.then(done, done);
      }
    }
    started?.release();
    done();
  }, [present]);
  // Tags arriving while the store line still moves wait for it to stop, then come one at a time.
  useLayoutChanges(eyebrow, { reduced: reducedMotion, crossfade: false,
    enterDelay: (n) => handoff.current ? handoff.current.remaining() + n * TAG_STAGGER : n * 90 });
  useLayoutChanges(statsRow, { reduced: reducedMotion });
  useLayoutChanges(storeRow, { reduced: reducedMotion });
  useLayoutChanges(body, { reduced: reducedMotion, fadeNew: false, crossfade: false, key: (el) => el.dataset.layoutKey ?? el.className });
  // E90: two seconds after the page opens, its commands must be fully visible; if not, the log says why.
  const probeId = game?.id;
  useEffect(() => {
    if (!probeId) return;
    const timer = window.setTimeout(() => {
      const list = actionList.current;
      if (!list) return;
      const style = getComputedStyle(list);
      if (Number(style.opacity) > .95 && list.childElementCount > 0) return;
      let frames = 0;
      const count = () => { frames++; if (frames < 60) requestAnimationFrame(count); };
      requestAnimationFrame(count);
      window.setTimeout(() => api.log("warn", `[ui] details page: commands not shown after 2 s, opacity=${style.opacity} transform=${style.transform} commands=${list.childElementCount} animation=${style.animationName}/${style.animationPlayState} frames_in_500ms=${frames} hidden=${document.hidden} focus=${document.hasFocus()}`), 500);
    }, 2000);
    return () => window.clearTimeout(timer);
  }, [probeId]);

  if (!game) return null;
  const played = game.playtimeMinutes;
  const lastSession = lastPlayed(game.lastPlayed);
  const releaseYear = info?.releaseDate?.match(/\b(?:19|20)\d{2}\b/)?.[0];

  // Andrea, 11 Dec (E90): opened again after a game, the page stayed without its commands, description and
  // credits: everything that entered through a script-driven animation stayed at its first, invisible frame,
  // while what came still from the Home showed. The entrance is now a CSS animation, which the browser
  // always takes to its end (same rise, blur and timing).
  const enter = (delay: number) => ({
    initial: false as const,
    "data-details-enter": reducedMotion ? "fade" : "",
    style: { "--details-enter-delay": `${delay}s` } as React.CSSProperties,
  });
  // What moved here from the Home has no entrance of its own.
  const still = {};
  const friends = game.source === "steam" && accounts?.steam.connected && !game.steamFamilyCopies && !game.steamLicenseRevoked
    ? <SteamFriends key={game.id + ":" + accounts.steam.user} appid={Number(game.sourceId)} /> : null;

  return (
    <motion.div className={sharing ? "details" : "details aster-screen-enter"} key={game.id} data-fullscreen-overlay={fullscreenOverlay || undefined}
      exit={backHome.current ? { opacity: 1 } : { opacity: 0, transition: { duration: .26, ease: [.4, 0, 1, 1] } }} inert={!present}>
      <div className="details-page" ref={page} data-details-zone={zone} data-has-media={media.length > 0 || undefined} inert={fullscreenOverlay}>
      <div className="details-body" ref={body}>
        <motion.div ref={eyebrow} className="details-eyebrow" {...(sharing ? still : enter(0.05))}>
          {passTitle ? <GamePassMark /> : game.emulationPlatform ? null : <SourceIcon source={game.source} />}
          <span>{passTitle ? "Xbox Game Pass" : sourceLabel(game)}</span>
          {game.tags?.includes("leaving") && <span className="details-leaving">{t("Leaving soon")}</span>}
          {game.tags?.includes("new") && <span>{t("New")}</span>}
          {info?.genres?.slice(0, 3).map((g) => <span key={g}>{g}</span>)}
        </motion.div>
        <motion.div className="details-title" {...(sharing && shared?.logo ? still : enter(0.02))}>
          <Img srcs={game.art.logo.length ? game.art.logo : info?.logo ?? []} className="details-logo" trim />
          <GameName name={game.name} />
        </motion.div>

        {isStoreItem(game) && (game.price || info?.metacritic != null || info?.userScore != null) && <motion.div ref={storeRow} className="hero-stats" {...(sharing ? still : enter(0.16))}>
          {storeGame.onAccount ? (
            <Stat value={t("On your account")} label={sourceLabel(game)} />
          ) : (
            game.price && <Stat value={t(game.price)} label={game.discount ? t("Price · {percent}% off", { percent: game.discount }) : t("Price")} />
          )}
          {info?.metacritic != null ? <Stat value={String(info.metacritic)} label={t("Critic score")} /> : null}
          {info?.userScore != null ? <Stat value={String(info.userScore)} label={t("User score")} /> : null}
        </motion.div>}
        {/* Only stats with a value: a game never played or not on this PC has none to show as a dash. */}
        {!isCatalog(game) && !isStoreItem(game) && !install && (played > 0 || lastSession || (hasAchievements && game.achievements) || info?.metacritic != null || info?.userScore != null || (game.installed && !!game.sizeBytes && !isEmulatedGame(game)) || (isEmulatedGame(game) && !!releaseYear)) && <motion.div ref={statsRow} className="hero-stats" {...(sharing ? still : enter(0.16))}>
          {played > 0 && <Stat value={playedTime(played)} label={t("Played")} />}
          {lastSession && <Stat value={lastSession} label={t("Last played")} />}
          {hasAchievements && game.achievements && <AchievementsStat a={game.achievements} onOpen={() => setAchievements(true)} />}
          {info?.metacritic != null ? <Stat value={String(info.metacritic)} label={t("Critic score")} /> : null}
          {info?.userScore != null ? <Stat value={String(info.userScore)} label={t("User score")} /> : null}
          {game.installed && !!game.sizeBytes && !isEmulatedGame(game) && <Stat value={size(game.sizeBytes)} label={t("On disk")} />}
          {/* Andrea, 10 Dec: an emulated game shows its year of release instead of its size, a figure it always has. */}
          {isEmulatedGame(game) && releaseYear && <Stat value={releaseYear} label={t("Release year")} />}
        </motion.div>}
        {(install || (isCatalog(game) && game.sizeBytes)) && <motion.div className="hero-stats" {...(sharing ? still : enter(0.16))}>
          {install ? <InstallStat install={install} total={game.sizeBytes} /> : <Stat value={size(game.sizeBytes)} label={t("Download size")} />}
        </motion.div>}

        <motion.div ref={actionList} className="details-actions" {...topActionScroll(page)} {...enter(0)}>
          {actions.map((act, n) => (
            <button
              key={act.id}
              type="button"
              data-details-action={act.id}
              aria-label={act.label}
              onPointerMove={act.id === "hltb" ? event => {
                if (event.pointerType === "mouse" && !playtimeOpen) setPlaytimeHovered(true);
              } : undefined}
              onPointerLeave={act.id === "hltb" ? () => setPlaytimeHovered(false) : undefined}
              className={`details-command btn ${act.primary ? "btn-play" : "btn-pill details-option"} ${n === focusedAction ? "is-focused" : ""} ${act.progress != null ? "has-progress" : ""} ${act.armed ? "is-armed" : ""} ${act.busy ? "is-busy" : ""}`}
              style={act.progress != null ? ({ "--progress": act.progress / 100 } as React.CSSProperties) : undefined}
              onFocus={() => {
                setZone("actions");
                focusAction(n);
              }}
              onTransitionEnd={(event) => {
                if ((event.propertyName === "grid-template-columns" || event.propertyName === "width") && n === focusedAction) refreshActionLayout((revision) => revision + 1);
              }}
              onClick={() => {
                setZone("actions");
                focusAction(n);
                if (act.id !== "uninstall" && act.id !== "quit" && act.id !== "remove") setArmed(false);
                act.run();
              }}
            >
              {act.id === "cancel" ? <CancelIcon /> : <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                {act.icon}
              </svg>}
              {act.id === "hltb"
                ? <PlaytimeLabel key={game.id} rows={playtime} active={n === focusedAction || playtimeHovered} paused={playtimeOpen} />
                : <span className="btn-label" aria-hidden="true"><span>{act.label}</span></span>}
            </button>
          ))}
        </motion.div>

        {isStoreItem(game) && game.source === "steam" && <p className="details-note is-info">{t("Steam purchases are unavailable in Aster")}</p>}
        {game.steamLicenseRevoked && <p className="details-note">{t("This game is no longer shared with your account")}</p>}
        {game.steamFamilyPoolSize || game.steamFamilyCopies ? <SteamFamily game={game} details friends={friends} /> : friends}
        {isCatalog(game) && game.tags?.includes("external") ? (
          <p className="details-note is-info">{gamePassPartner(game) ? sourceLabel(game) : t("This game installs through its publisher's launcher. The Xbox app can start the install.")}</p>
        ) : (
          ((isCatalog(game) && offAccount) || (!isStoreItem(game) && !storeGame.asking && storeGame.offAccount)) && !install && <p className="details-note">{t("This game isn't on your Microsoft account. Without an active Game Pass or a purchase it won't start after downloading.")}</p>
        )}
        {info?.description && (
          <motion.div className="details-desc" {...enter(0.28)}>
            <ScrollingDescription className="details-description-viewport" key={game.id} text={info.description} />
          </motion.div>
        )}
        {!!(info?.developers?.length || info?.publishers?.length || info?.releaseDate) && (
          <motion.div className="details-credits" {...enter(0.32)}>
            {info?.developers?.[0] && <span>{info.developers[0]}</span>}
            {info?.publishers?.[0] && info.publishers[0] !== info?.developers?.[0] && <span>{info.publishers[0]}</span>}
            {info?.releaseDate && <span>{info.releaseDate}</span>}
          </motion.div>
        )}
        {!!info?.features?.length && (
          <motion.div className="details-tags" {...enter(0.34)}>
            {info.features.map((f) => <span key={f}>{featureLabel(f)}</span>)}
          </motion.div>
        )}
      </div>

      {showCover && <motion.div
        className="details-card"
        initial={{ opacity: 0, x: 140, rotateY: -38, scale: 0.92 }}
        animate={{ opacity: 1, x: 0, rotateY: -14, scale: 1 }}
        transition={{ ...spring.soft, delay: 0.08 }}
      >
        <div className={`details-card-frame${squareCover ? " is-square" : ""}`}>
          <Img srcs={pcCoverSources(game, squareCover, gogPortrait)} storePortrait={!squareCover && !game.emulationPlatform && game.source !== "custom"} className={`details-card-img${isUninstalledGog(game) ? " preserve-cover" : ""}`} cacheLocalCover showLoading
            fallback={
              <div
                className="cover-placeholder"
                data-initial={game.name.trim()[0]?.toUpperCase()}
                style={{ "--h1": placeholderHue(game.name), "--h2": (placeholderHue(game.name) + 42) % 360 } as React.CSSProperties}
              >
                <span>{game.name}</span>
              </div>
            } />
          <div className="cover-gloss" />
        </div>
      </motion.div>}

      {media.length > 0 && (
        <motion.section className={`shots ${zone === "shots" ? "is-active" : ""}`} aria-label={t("Media")} {...enter(0.36)}>
          <div className={`shots-rail${shotEdges.before ? " has-before" : ""}${shotEdges.after ? " has-after" : ""}`}
            ref={shots} onScroll={(event) => updateShotEdges(event.currentTarget)}>
            {media.map((item, n) => (
              <button type="button"
                key={mediaKey(item)}
                data-media-kind={item.kind}
                aria-label={item.kind === "video" ? item.title?.trim() || `${t("Trailers")} ${n + 1}` : `${t("Screenshots")} ${n - videos.length + 1}`}
                onFocus={(event) => {
                  lastShotFocus.current = { node: event.currentTarget, scope: mediaScope };
                  setZone("shots");
                  setShotId(mediaKey(item));
                }}
                className={`shot ${zone === "shots" && n === si ? "is-focused" : ""}`}
                onClick={() => {
                  setZone("shots");
                  setShotId(mediaKey(item));
                  view(n);
                }}
              >
                <ShotPicture key={`${game.id}|${associationRevision}|${item.url}|${item.kind === "video" ? item.thumb ?? "" : ""}`} item={item}
                  gameId={game.id} present={present} focused={zone === "shots" && n === si && !fullscreenOverlay}
                  screenshot={item.kind === "video" ? screenshots[n] : undefined}
                  title={item.kind === "video" ? item.title?.trim() || `${t("Trailers")} ${n + 1}` : ""}
                  fallbackTitle={item.kind === "video" && trailerIdentity(item.url) !== activeTrailerId} />
                {item.kind === "video" && (
                  <span className="shot-play">
                    <svg viewBox="0 0 24 24"><path d="M8 5.2v13.6L19 12z" /></svg>
                  </span>
                )}
                {item.kind === "video" && trailerIdentity(item.url) === activeTrailerId &&
                  <span className="shot-primary-trailer">{t("Primary trailer")}</span>}
              </button>
            ))}
          </div>
        </motion.section>
      )}
      </div>

      <AnimatePresence>
        {steamCancel.dialog}
        {pickingEdition && storeGame.found && (
          <EditionPicker key="edition" found={storeGame.found} owned={storeGame.owned} onClose={() => setPickingEdition(false)} onInstall={() => installEdition(game, storeGame.found!)} />
        )}
        {pickingDlc && gameDlcs.length > 0 && (
          <EditionPicker key="dlc" found={dlcEditions(game, gameDlcs)} owned={Object.fromEntries(gameDlcs.map((dlc) => [dlc.id, dlc.owned]))}
            onClose={() => setPickingDlc(false)} onInstall={() => {}} use={dlcChoice(game, gameDlcs)} />
        )}
        {choosing && (
          <PackagePicker key="packages" game={game} items={choosing.items} onClose={() => setChoosing(null)} onInstall={(packages, origin) => {
            if (game.source === "xbox") useStore.setState({ installAsk: { id: game.id, packages, anyway: choosing.anyway } });
            else void startInstall(game, choosing.anyway, packages, undefined, origin);
          }} />
        )}
        {askingInstall && (
          <StoreInstallDialog key="store-install" game={game} onClose={() => useStore.setState({ installAsk: null })}
            onInstall={(choice, origin) => void startInstall(game, askingInstall.anyway, askingInstall.packages, choice, origin)} />
        )}
      </AnimatePresence>

      {programFolder && <FolderPicker mode="executable" cancelDirect initial={programFolder} title={t("Choose the game's program")}
        onDone={(path) => {
          setProgramFolder(null);
          if (path) void startInstall(game, true, undefined, { program: path });
        }} />}

      {playtimeOpen && <PlaytimeDialog game={game.name} rows={playtime} close={() => {
        setPlaytimeOpen(false);
        actionList.current?.querySelector<HTMLButtonElement>('[data-details-action="hltb"]')?.focus({ preventScroll: true });
      }} />}
      <AnimatePresence>{achievements && <AchievementList game={game} list={achRead?.list ?? null} error={achRead?.error ?? null} catalogOnly={achRead?.catalogOnly}
        onChanged={() => refreshAchievements((previous) => previous + 1)}
        onClose={() => setAchievements(false)} />}</AnimatePresence>

      <AnimatePresence>
        {viewer !== null && viewing && (
          <motion.div className="viewer" data-idle={viewerIdle || undefined} onClick={() => setViewer(null)} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
            {viewing.kind === "video" && youtubeVideoId(viewing.url) ? (
              <YouTubeTrailerViewer key={viewing.url} id={youtubeVideoId(viewing.url)!} title={viewing.title ?? game.name} />
            ) : viewing.kind === "video" ? (
              <>
                <TrailerPlayer key={viewing.url} video={viewing} paused={paused} onEnd={() => setViewer(null)} />
                {paused && (
                  <span className="viewer-paused">
                    <svg viewBox="0 0 24 24"><path d="M8 5.2v13.6L19 12z" /></svg>
                  </span>
                )}
              </>
            ) : (
              <AnimatePresence mode="popLayout" initial={false}>
                <motion.img
                  key={viewer.key}
                  src={toSrc(viewing.url)}
                  alt=""
                  initial={{ opacity: 0, scale: 0.96 }}
                  animate={{ opacity: 1, scale: 1 }}
                  exit={{ opacity: 0 }}
                  transition={{ duration: 0.4, ease }}
                />
              </AnimatePresence>
            )}
            <div className="viewer-count">
              {viewerIndex >= 0 && `${viewerIndex + 1} / ${media.length}`}
              {viewing.kind === "video" && viewing.title ? `${viewerIndex >= 0 ? " · " : ""}${viewing.title}` : ""}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </motion.div>
  );
}
