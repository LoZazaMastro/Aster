import { SuspendedSurface } from "./surface";
import { AsterLoader } from "./components/AsterLoader";
import { SteamLicense, useSteamLicense } from "./components/SteamLicense";
import { AsterListening } from "./components/AsterListening";
import { syncNativePadIdentity } from "./nativePadIdentity";
import { applyControllerBatteries } from "./controllerBatteryState";
import { nativePadProfile } from "./padProfiles";
import { controllerNoticesReady, controllersChanged } from "./controllerNotice";
import { measureStartup, startupMark } from "./startupTrace";
import { useShellBootUsable } from "./shellBootUsable";
import { syncProviderSpeakerLevels, watchAsterWebviewAudio } from "./speakerCalibration";
import { useCinemaPlayerOpen, useCinemaDownloadActivity, watchCinemaDownloadActivity, watchCinemaDownloadCompletions } from "./cinemaState";
import { openAsterSettings } from "./settingsRoute";
import { endScreensaverPreview, onScreensaverPreview } from "./screensaverPreview";
import { AnimatePresence, MotionConfig, motion, useReducedMotion } from "motion/react";
import { flushSync } from "react-dom";
import { lazy, memo, startTransition, Suspense, useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import { logDashboard, WindowDashboard, type AsterDashboardFrame, type DashboardTrace } from "./components/WindowDashboard";
import { Background, preloadBackground } from "./components/Background";
import { Boundary, ViewBoundary } from "./components/Boundary";
import { CancelPrompt } from "./components/CancelPrompt";
import { StoreAccountPrompt } from "./components/StoreAccountPrompt";
import { HintBar } from "./components/Hints";
import { GameQuickMenu } from "./components/GameQuickMenu";
import { GameTheme } from "./components/GameTheme";
import { Img } from "./components/Img";
import { InterfaceMusic } from "./components/InterfaceMusic";
import { useDiscordMusicHold } from "./discord";
// Steam friends notifications are watched from start, not only when Settings or the widget is open.
import "./steamFriendNotices";
import "./musicLastSource";
import { diveIntoEye, HomeIntro } from "./components/HomeIntro";
import { homeIntroPlaying, introPupil, useHomeIntroPlaying } from "./homeIntro";
import { ModeTransition } from "./components/GamingSplash";
import "./components/startup-welcome.css";
import { AsterIntro, INTRO_DURATION, STARTUP_INTRO_VARIANT } from "./components/AsterIntro";
import { LaunchOverlay } from "./components/LaunchOverlay";
import { SaveConflictSheet } from "./components/SaveConflict";
import { YouTubeSite } from "./components/YouTubeSite";
import { holdSiteMusic } from "./gameThemePreviewAudio";
import { QuickMenu } from "./components/QuickMenu";
import { clearControlCenterWindow, controlCenterWindowTarget, ownsControlCenterWindow, controlCenterPresented, closePanelOverlay, handlingPanelExit, reversePanelExit, makeControlCenterWindow, requestControlCenterWindowClose } from "./controlCenterWindow";
import { markControlCenterRequest, markControlCenterStep } from "./controlCenterTrace";
import { NewsWidget } from "./components/ControlCenterWidgets";
import { Search } from "./components/Search";
import { ControlCenterFirstVisit, NavigationFirstVisit, ShellGuideContext, useGuidePending, WindowDashboardFirstVisit } from "./components/FirstVisitGuide";
import { SectionRibbonProvider } from "./components/SectionRibbon";
import { useNewsReaderOpen } from "./newsReaderPresence";
import { Toasts } from "./components/Toasts";
import { UpdateOffer, UpdateScreen } from "./components/Update";
import { NewConsoleOffer } from "./components/NewConsoleOffer";
import { XboxSavesNotice } from "./components/XboxSavesNotice";
import { SetupPadPermission } from "./components/SetupPadPermission";
import { SteamQrOffer } from "./components/SteamQrOffer";
import { XboxSignInOffer } from "./components/XboxSignInOffer";
import { PadShortcutsNote } from "./components/PadShortcuts";
import { tabOrder, timeText, TopBar, useClock } from "./components/TopBar";
import { useShellWeather, type ShellWeather } from "./components/TopBarWeather";
import { WeatherMark } from "./components/WeatherMark";
import { api, isTauri, toSrc } from "./api";
import { cancelPreloads, loadImage, Priority } from "./artLoader";
import { publishRuntimeMode, refreshRuntimeMode, useRuntimeMode } from "./runtimeMode";
import { dateText } from "./clock";
import { updateRuntimeIcon } from "./runtimeIcon";
import { useFocusedTileAccent, useInterfaceAccent } from "./artworkAccent";
import { setPadLight } from "./padLight";
import { beginGuideExit, invoke, presentGuide, restoreGuide, stremioStatus } from "./asterApi";
import { spotifyConnectStatus, spotifyProfileStatus, spotifyWebStatus } from "./spotifyConnect";
import { watchSpotifySession } from "./spotifyCatalog";
import { youtubeMusicStatus } from "./youtubeMusic";
import { watchYouTubeMusicSession } from "./youtubeMusicCatalog";
import { watchInstalledGameThemes } from "./components/GameThemeBatch";
import { useServiceLinks } from "./serviceLinks";
import { usePageHidden } from "./hooks";
import { configureGamingCursor, configureHomeShortcut, homeFromNative, idleFor, Layer, markNativeGuidePresentation, screensaverInputBlocked, setBackgroundInput, setHomeHandler, setPadHaptics, setWakeHandler, startInput, textEntryBlocksHome, useInput, useScreensaverInputBlocked, useTextEntryActive } from "./input";
import { sound, wakeSound, warmUpSound } from "./sound";
import { closeMusicStage, useMusic } from "./music";
import { errorText, languageReady, loadLanguage, setLanguage, t } from "./i18n";
import { notify, useNotifications } from "./notifications";
import { cachedGameInfo, fetchGameInfo } from "./gameInfo";
import { youtubeVideoId } from "./gameMedia";
import { backgroundTrailer, isStoreTrailer, preferredTrailer } from "./trailerPreference";
import { asterFocused, boot, flushSettings, gameById, gamesRunning, hasEmulatedGames, isGame, padIsFree, toast, useStore, wireEvents } from "./store";
import { activeDownload, downloadLease } from "./downloadActivity";
import { useActivityRows } from "./activityRows";
import { logoViewBox } from "./util";
import { weatherConditionName } from "./weatherLocations";
import { Details } from "./views/Details";
import { GamePass, XboxStore } from "./views/GamePass";
import { Apps } from "./views/Apps";
import { Home } from "./views/Home";
import { Library } from "./views/Library";
import { Settings } from "./views/Settings";
import { Setup } from "./views/Setup";
import { Steam } from "./views/Steam";

/** One minute, the shortest choice in Settings › Show the screensaver after (Andrea, 9 Dec). */
const AMBIENT_AFTER = 60_000;
const LocalMusicTab = lazy(() => import("./views/LocalMusicBigPicture").then((module) => ({ default: module.LocalMusicBigPicture })));
const SpotifyTab = lazy(() => import("./views/MediaTab").then((module) => ({ default: module.SpotifyTab })));
const YouTubeMusicTab = lazy(() => import("./views/YouTubeMusicTab").then((module) => ({ default: module.YouTubeMusicTab })));
const StreamingTab = lazy(() => import("./views/StreamingTab").then((module) => ({ default: module.StreamingTab })));
const TonightTab = lazy(() => import("./views/Tonight").then((module) => ({ default: module.Tonight })));
const DiscordTab = lazy(() => import("./views/DiscordTab").then((module) => ({ default: module.DiscordTab })));
const MusicStageHost = lazy(() => import("./components/MusicStageHost").then((module) => ({ default: module.MusicStageHost })));

// These follow the store themselves; a tab changing is no reason to render all of them again.
/** Keep visited tabs mounted so returning restores focus and scroll without prebuilding every catalog at startup. */
function RetainedTab({ selected, warm = false, children }: { selected: boolean; warm?: boolean; children: React.ReactNode }) {
  const [visited, setVisited] = useState(selected);
  useEffect(() => { if (selected) setVisited(true); }, [selected]);
  return <div className={`view ${selected ? "is-active" : ""}`}>{selected || visited || warm ? <ViewBoundary selected={selected}>{children}</ViewBoundary> : null}</div>;
}

/* The first opening of a tab used to pay for everything at once: its code, its first render and its
   first readings. Once the Home is on screen and nobody is touching anything, the tabs of the bar are
   prepared one at a time, in the bar's order: the code is loaded, then the tab is mounted hidden and
   inert (as a tab already visited is), in a transition a key press interrupts. Nothing is prepared
   while a game runs or starts, during the setup, or while the user is moving around. */
const WARM_START_MS = 1500;
const WARM_QUIET_MS = 1200;
const WARM_GAP_MS = 350;
const WARM_CODE: Partial<Record<string, () => Promise<unknown>>> = {
  music: () => import("./views/LocalMusicBigPicture"),
  spotify: () => import("./views/MediaTab"),
  youtubeMusic: () => import("./views/YouTubeMusicTab"),
  streaming: () => import("./views/StreamingTab"),
};
// News is read ahead on its own (preloadHeadlines); Discord connects when it mounts, so it waits to be opened.
const WARM_VIEWS = new Set(["apps", "library", "steam", "gamepass", "xboxstore", "settings", "music", "spotify", "youtubeMusic", "streaming"]);
const NOTHING_WARM: ReadonlySet<string> = new Set();
const MOUNT_AHEAD: boolean = false;

function useWarmTabs(ready: boolean) {
  const [warm, setWarm] = useState(NOTHING_WARM);
  const prepared = useRef(new Set<string>());
  useEffect(() => {
    if (!ready) return;
    let stopped = false;
    let timer = 0;
    let idle = 0;
    const step = () => {
      if (stopped) return;
      if (idleFor() < WARM_QUIET_MS) { timer = window.setTimeout(step, WARM_QUIET_MS); return; }
      const shown = useStore.getState().view;
      const id = tabOrder().find((tab) => WARM_VIEWS.has(tab) && tab !== shown && !prepared.current.has(tab));
      if (!id) return;
      idle = requestIdleCallback(() => {
        const started = performance.now();
        void (WARM_CODE[id]?.() ?? Promise.resolve()).catch(() => {}).then(() => {
          if (stopped) return;
          prepared.current.add(id);
          // Only the code is loaded ahead. Mounting the tabs hidden was tried and switched off: measured in
          // the app, a tab that was not prepared opens as fast as one that was (News 117 ms, Music 118 ms),
          // while every hidden tab held its pictures and data in memory, and pictures elsewhere stopped loading.
          if (MOUNT_AHEAD) startTransition(() => setWarm((previous) => new Set(previous).add(id)));
          timer = window.setTimeout(() => { startupMark(`tab-prepared ${id}`, started, "ok"); step(); }, WARM_GAP_MS);
        });
      }, { timeout: 4000 });
    };
    timer = window.setTimeout(step, WARM_START_MS);
    return () => { stopped = true; window.clearTimeout(timer); cancelIdleCallback(idle); };
  }, [ready]);
  return warm;
}
const HomeTab = memo(Home);
const AppsTab = memo(Apps);
const LibraryTab = memo(Library);
const SteamTab = memo(Steam);
const GamePassTab = memo(GamePass);
const XboxStoreTab = memo(XboxStore);
const SettingsTab = memo(Settings);
const Page = memo(Details);
const Menu = memo(QuickMenu);
const SearchOverlay = memo(Search);

// The tap that wakes the screen must not also press whatever sits under the finger.
let swallowClicksUntil = 0;
window.addEventListener(
  "click",
  (e) => {
    if (Date.now() < swallowClicksUntil) {
      swallowClicksUntil = 0;
      e.stopPropagation();
      e.preventDefault();
    }
  },
  true,
);

/** Console-style screensaver: after a quiet spell the chrome dissolves and only the art stays. */
function useAmbient(ready: boolean, allowed: boolean, timeout: number, interrupted: boolean) {
  const [requested, setAmbient] = useState(false);
  const inputBlocked = useScreensaverInputBlocked();
  const blocked = interrupted || inputBlocked;
  const ambient = requested && !blocked;
  const readyAt = useRef<number | null>(null);
  useEffect(() => {
    if (!ready) readyAt.current = null;
    else readyAt.current ??= performance.now();
    const since = readyAt.current;
    if (since === null || !allowed || blocked) {
      setAmbient(false);
      return;
    }
    // The quiet spell counts from when the screensaver became possible again: back from a long game (whose
    // input never reaches Aster) it started at once, over the fade out of the game.
    const allowedAt = performance.now();
    const timer = setInterval(() => {
      // Not while another window is in front of Aster (an app, a browser).
      if (!document.hasFocus() || screensaverInputBlocked()) return;
      const now = performance.now();
      if (Math.min(idleFor(), now - since, now - allowedAt) >= timeout) setAmbient(true);
    }, 1000);
    return () => clearInterval(timer);
  }, [ready, allowed, blocked, timeout]);
  useEffect(() => {
    setWakeHandler(() => {
      if (!ambient || screensaverInputBlocked()) return false;
      setAmbient(false);
      return true;
    });
    if (!ambient) return;
    const wakeOnTouch = () => {
      if (screensaverInputBlocked()) return;
      swallowClicksUntil = Date.now() + 600;
      setAmbient(false);
    };
    const wakeOnMouse = (event: PointerEvent) => {
      if (event.pointerType === "mouse") setAmbient(false);
    };
    window.addEventListener("pointerdown", wakeOnTouch, { once: true });
    window.addEventListener("pointermove", wakeOnMouse, { passive: true });
    return () => {
      window.removeEventListener("pointerdown", wakeOnTouch);
      window.removeEventListener("pointermove", wakeOnMouse);
    };
  }, [ambient]);
  // X on Settings › Screensaver: show it now; once it wakes, back to Settings.
  useEffect(() => onScreensaverPreview(() => {
    if (interrupted || screensaverInputBlocked()) endScreensaverPreview();
    else setAmbient(true);
  }), [interrupted]);
  useEffect(() => { if (!ambient) endScreensaverPreview(); }, [ambient]);
  return ambient;
}


/** How long the screensaver stays on one game before it moves to the next. */
const SHOWCASE_STEP = 16_000;
/** Andrea, 11 Dec: the next game's trailer not ready (its first 5 seconds) by this much of the current one's playback:
 *  another game takes its place. */
const SHOWCASE_REPLACE_AFTER = 25_000;
/** However the next ones are doing, past this the screensaver moves on. */
const SHOWCASE_LONGEST = 50_000;
/** A YouTube trailer not on screen this long after its turn came (the one before held meanwhile): the next game. */
const SHOWCASE_YOUTUBE_LIMIT = 22_000;
const SHOWCASE_PROMOTED_DIRECT_LIMIT = 3000;
/** Time to leave a stopped picture while the next source is prepared. */
const SHOWCASE_FROZEN_LIMIT = 6500;
const SHOWCASE_RETRY_DELAY = 90_000;
/** Games looked at, at most, to find the next one with a trailer. */
const SHOWCASE_PROBES = 12;
const SHOWCASE_CONCURRENT_LOOKUPS = 3;
const SHOWCASE_LOOKUP_WAIT = 2400;

type ShowcaseKind = "direct" | "youtube" | "none";
interface ShowcasePick { id: string; kind: ShowcaseKind; manifest?: string; chosenAt: number }

/** What the screensaver can play for a game, as Background's trailer would: a trailer Aster streams itself (Steam,
 *  Xbox), one from YouTube, or none. */
function showcaseKind(id: string, info: Awaited<ReturnType<typeof fetchGameInfo>> | undefined): Pick<ShowcasePick, "kind" | "manifest"> {
  const preferred = useStore.getState().settings?.aster?.preferredGameTrailers?.[id];
  const manifest = backgroundTrailer(info, preferred);
  if (manifest) return { kind: "direct", manifest };
  return { kind: youtubeVideoId(preferredTrailer(info, preferred) ?? info?.videos?.[0]?.url ?? "") ? "youtube" : "none" };
}

/** Rotate trailers through the library, keeping the current image while the next video gets ready. */
function useShowcase(ambient: boolean) {
  useEffect(() => {
    if (!ambient) return;
    const state = useStore.getState();
    const pool = [...new Set(state.games.filter((game) => !game.hidden && isGame(game)).map((game) => game.id))];
    let stopped = false;
    const timers = new Map<number, () => void>();
    const wait = (ms: number) => new Promise<void>((resolve) => {
      const timer = window.setTimeout(() => { timers.delete(timer); resolve(); }, ms);
      timers.set(timer, resolve);
    });
    const began = performance.now();
    const seconds = (ms: number) => (ms / 1000).toFixed(1);
    const nameOf = (id: string) => gameById(id)?.name ?? id;
    const log = (line: string) => { if (isTauri) void api.log("info", `screensaver: ${line}`); };
    const stats = { shown: 0, extended: 0, replaced: 0, youtubeLate: 0, directLate: 0, skipped: 0 };
    const onHome = state.view === "home" && !state.detailsId;
    const initial = onHome ? state.selectedId ?? state.focusId : null;
    let last = initial && pool.includes(initial) ? initial : null;
    let lastStill = false;
    /** Games without a trailer: left out of the rounds for this screensaver. */
    const noTrailer = new Set<string>();
    const knownVideos = new Map<string, Pick<ShowcasePick, "kind" | "manifest">>();
    for (const id of pool) {
      const info = cachedGameInfo(id);
      if (!info) continue;
      const kind = showcaseKind(id, info);
      if (kind.kind !== "none") knownVideos.set(id, kind);
      else noTrailer.add(id);
    }
    const retryAt = new Map<string, number>();
    const usable = (id: string) => !noTrailer.has(id) && (retryAt.get(id) ?? 0) <= performance.now();
    const failed = (id: string) => retryAt.set(id, performance.now() + SHOWCASE_RETRY_DELAY);
    const stillPlaying = (id: string | null) => {
      const state = useStore.getState();
      return state.showcaseShownId === id && state.showcaseStoppedId !== id;
    };
    const shuffle = (ids: string[]) => {
      for (let i = ids.length - 1; i > 0; i--) {
        const j = Math.floor(Math.random() * (i + 1));
        [ids[i], ids[j]] = [ids[j], ids[i]];
      }
      return ids;
    };
    // The game already on screen counts as the first one in this round.
    let bag = shuffle(pool.filter((id) => id !== last));
    const priority = (id: string) => knownVideos.get(id)?.kind === "direct" ? 2 : knownVideos.has(id) ? 1 : 0;
    bag.sort((a, b) => priority(a) - priority(b));
    let stillBag = shuffle(pool.filter((id) => id !== last));
    const draw = (): string | null => {
      if (!bag.length) {
        bag = shuffle(pool.filter((id) => !noTrailer.has(id)));
        // The new round never opens on the game the last one closed with.
        if (bag.length > 1 && bag[bag.length - 1] === last) bag.unshift(bag.pop()!);
      }
      return bag.pop() ?? null;
    };
    const show = (id: string, still: boolean) => {
      last = id;
      if (still) stats.shown++;
      // A game with only a picture is on screen at once, under its own name; a trailer after a picture
      // has no trailer to wait behind, so its name comes with its picture too.
      useStore.setState({
        showcaseId: last, showcaseStill: still, showcaseNextVideo: null, showcaseStoppedId: null, showcaseStoppedAt: null,
        ...(still ? { showcaseShownId: last } : lastStill ? { showcaseShownId: null } : {}),
      });
      lastStill = still;
    };
    const neutral = () => useStore.setState({
      showcaseId: null, showcaseStill: false, showcaseShownId: null, showcaseStoppedId: null, showcaseStoppedAt: null, showcaseNextVideo: null,
    });
    useStore.setState({ showcaseOn: true, showcaseId: last, showcaseShownId: null, showcaseStill: false });
    log(`started over ${state.detailsId ? "a game page" : `the ${state.view} tab`}, ${pool.length} games, trailers on`);

    const pending = new Map<string, { started: number; lookup: Promise<void> }>();
    const pick = async (preferDirect: boolean, avoid: string | null): Promise<ShowcasePick | null> => {
      const candidates = new Set<string>();
      const deadline = performance.now() + SHOWCASE_LOOKUP_WAIT;
      const candidate = (id: string) => {
        const found = knownVideos.get(id);
        return found && usable(id) ? { id, ...found, chosenAt: performance.now() } : undefined;
      };
      const finish = (picked?: ShowcasePick) => {
        const remaining = Array.from(candidates).filter((id) => id !== picked?.id && !noTrailer.has(id));
        // Keep any unresolved candidates and let the untouched part of the current round go first.
        bag.unshift(...remaining.filter((id) => !knownVideos.has(id)));
        bag.push(...remaining.filter((id) => id !== avoid && knownVideos.has(id)).reverse());
        return picked ?? null;
      };
      while (!stopped && candidates.size < Math.min(SHOWCASE_PROBES, pool.length)) {
        const id = draw();
        if (!id || candidates.has(id)) break;
        candidates.add(id);
        if (id === avoid && pool.length > 1) continue;
        const cached = candidate(id);
        if (cached && (!preferDirect || cached.kind === "direct")) return finish(cached);
      }
      const found = () => [...candidates].filter((id) => id !== avoid || pool.length === 1).map(candidate)
        .filter((entry): entry is ShowcasePick => !!entry);
      const cold = [...candidates].filter((id) => id !== avoid && usable(id) && !knownVideos.has(id));
      const probe = (id: string) => {
        const active = pending.get(id);
        if (active) return active.lookup;
        const lookup = fetchGameInfo(id).then((info) => {
          if (stopped) return;
          const found = showcaseKind(id, info);
          if (found.kind !== "none") knownVideos.set(id, found);
          else { noTrailer.add(id); stats.skipped++; }
        }).catch(() => undefined).finally(() => pending.delete(id));
        pending.set(id, { started: performance.now(), lookup });
        return lookup;
      };
      let expired: Promise<void> | undefined;
      while (!stopped && cold.length && performance.now() < deadline) {
        const available = found();
        if (available.some((entry) => !preferDirect || entry.kind === "direct")) break;
        const fresh = [...pending.values()].filter((entry) => performance.now() - entry.started < SHOWCASE_STEP);
        const slots = Math.min(SHOWCASE_CONCURRENT_LOOKUPS - fresh.length, SHOWCASE_PROBES - pending.size);
        const batch = cold.splice(0, Math.max(0, slots)).filter((id) => !pending.has(id)).map(probe);
        const ongoing = batch.length ? batch : fresh.map((entry) => entry.lookup);
        if (!ongoing.length) break;
        const timeout = expired ??= wait(Math.max(0, deadline - performance.now()));
        const earlyDirect = preferDirect && !avoid ? [...batch, ...fresh.map((entry) => entry.lookup)].map((lookup) =>
          lookup.then(() => found().some((entry) => entry.kind === "direct") ? undefined : timeout)) : [];
        await Promise.race([Promise.all(ongoing), timeout, ...earlyDirect]);
      }
      const available = found();
      return finish(stopped ? undefined : (preferDirect ? available.find((entry) => entry.kind === "direct") : undefined) ?? available[0]);
    };
    const waitForPick = async (avoid: string | null, playing: boolean, quickRetries = 0) => {
      if (!pool.length) return null;
      const first = !avoid;
      const pictureAt = performance.now() + SHOWCASE_LONGEST;
      while (!stopped) {
        if (playing && !stillPlaying(avoid)) return null;
        if (document.hidden) { await wait(1000); continue; }
        const found = await pick(first, avoid ?? (lastStill && pool.length > 1 ? last : null));
        if (stopped || found) return found;
        if (!playing || useStore.getState().showcaseShownId !== avoid || performance.now() >= pictureAt) {
          // Prefer titles known to have no trailer. In an offline catalog a title with no known
          // source can still act as a picture, but no upcoming trailer is ever used as its poster.
          const eligible = (id: string) => !knownVideos.has(id) && (id !== last || pool.length === 1);
          stillBag = stillBag.filter(eligible);
          if (!stillBag.length) stillBag = shuffle(pool.filter(eligible));
          const knownStill = stillBag.findLastIndex((id) => noTrailer.has(id));
          const still = knownStill < 0 ? stillBag.pop() : stillBag.splice(knownStill, 1)[0];
          if (still) { preloadBackground(gameById(still) ?? undefined); show(still, true); }
        }
        // A queued YouTube trailer has already played during priming and can end before a full step.
        const delay = quickRetries > 0 ? 750 : SHOWCASE_STEP;
        if (quickRetries > 0) quickRetries--;
        const nextSearch = performance.now() + delay;
        while (!stopped && performance.now() < nextSearch && (!playing || stillPlaying(avoid))) {
          await wait(Math.min(500, nextSearch - performance.now()));
        }
      }
      return null;
    };
    const spareDirect = (avoid: string, failed: string): ShowcasePick | undefined => {
      const eligible = (id: string) => id !== avoid && id !== failed && usable(id) && knownVideos.get(id)?.kind === "direct";
      const store = bag.findLastIndex((id) => eligible(id) && isStoreTrailer(knownVideos.get(id)?.manifest));
      const index = store < 0 ? bag.findLastIndex(eligible) : store;
      if (index < 0) return undefined;
      const id = bag.splice(index, 1)[0];
      return { id, ...knownVideos.get(id)!, chosenAt: performance.now() };
    };
    const prepare = (next: ShowcasePick) => {
      useStore.setState({ showcaseNextVideo: { id: next.id, status: "loading" } });
      const logo = gameById(next.id)?.art.logo[0];
      const src = logo ? toSrc(logo) : "";
      cancelPreloads(new Set(src ? [src] : []), Priority.near, "screensaver-logo");
      if (!src) return;
      void loadImage(src, Priority.preload, "screensaver-logo").then((image) => {
        const { showcaseId, showcaseNextVideo } = useStore.getState();
        if (!stopped && image && (showcaseId === next.id || showcaseNextVideo?.id === next.id)) {
          void logoViewBox(src, image);
        }
      });
    };
    /** How long the trailer of `id` takes to be on screen, or null if it never presented. */
    const until = async (id: string, limit: number) => {
      const since = performance.now();
      while (!stopped) {
        const { showcaseShownId, showcaseStoppedId } = useStore.getState();
        const elapsed = performance.now() - since;
        if (showcaseShownId === id) {
          stats.shown++;
          return elapsed;
        }
        if (showcaseStoppedId === id || elapsed >= limit) return null;
        await wait(Math.min(250, limit - elapsed));
      }
      return null;
    };
    const discardStart = (pick: ShowcasePick) => {
      failed(pick.id);
      if (pick.kind === "youtube") stats.youtubeLate++;
      else stats.directLate++;
    };

    const trailersLoop = async () => {
      // Keep the trailer already playing on the Home. On a cold start, prefer a direct stream if available.
      let current: ShowcasePick | null = null;
      let currentPlaying = true;
      let replaceImmediately = false;
      await wait(0);
      if (stopped) return;
      const onScreen = last ? knownVideos.get(last) : undefined;
      if (last && onScreen && useStore.getState().showcaseShownId === last) {
        current = { id: last, ...onScreen, chosenAt: performance.now() };
        stats.shown++;
        log(`first: ${nameOf(last)}, already on screen`);
      } else {
        const first = await waitForPick(null, false);
        if (stopped || !first) return;
        prepare(first);
        show(first.id, false);
        current = first;
        const limit = first.kind === "youtube" ? SHOWCASE_YOUTUBE_LIMIT : 15_000;
        const shownIn = await until(first.id, limit);
        if (stopped) return;
        currentPlaying = shownIn !== null;
        if (!currentPlaying) {
          discardStart(first);
          neutral();
        }
        log(`first: ${nameOf(first.id)} (${first.kind}), ${shownIn === null ? `not on screen after ${seconds(limit)} s` : `on screen in ${seconds(shownIn)} s`}`);
      }
      while (!stopped && current) {
        if (pool.length === 1 && currentPlaying) {
          while (!stopped && stillPlaying(current.id)) await wait(500);
          if (stopped) return;
          const stoppedId = current.id;
          failed(stoppedId);
          neutral();
          current = await waitForPick(null, false);
          if (stopped || !current) return;
          show(current.id, false);
          currentPlaying = await until(current.id, current.kind === "youtube" ? SHOWCASE_YOUTUBE_LIMIT : 15_000) !== null;
          if (stopped) return;
          if (!currentPlaying) {
            discardStart(current);
            neutral();
          }
          continue;
        }
        let playingSince = performance.now();
        const previous = current.id;
        const afterYouTube = current.kind === "youtube";
        const found = (currentPlaying ? await pick(false, previous)
          ?? (afterYouTube ? spareDirect(previous, previous) : null)
          ?? await waitForPick(previous, true, afterYouTube ? 2 : 0) : null)
          ?? (!stopped ? spareDirect(previous, previous) ?? await waitForPick(previous, false) : null);
        if (stopped || !found) return;
        let next: ShowcasePick = found;
        prepare(next);
        while (!stopped && !replaceImmediately && currentPlaying && stillPlaying(current.id) &&
            performance.now() - playingSince < SHOWCASE_STEP) {
          await wait(Math.min(400, SHOWCASE_STEP - (performance.now() - playingSince)));
        }
        replaceImmediately = false;
        // The current picture stays in place until the queued player can actually play.
        let replaced = 0;
        let extended = false;
        let failedAt: number | undefined;
        let promote = false;
        while (!stopped) {
          if (document.hidden) {
            const hiddenAt = performance.now();
            await wait(1000);
            const offscreen = performance.now() - hiddenAt;
            playingSince += offscreen;
            next.chosenAt += offscreen;
            if (failedAt !== undefined) failedAt += offscreen;
            continue;
          }
          const playing = performance.now() - playingSince;
          if (failedAt !== undefined && stillPlaying(current.id)) {
            failedAt = undefined;
            retryAt.delete(current.id);
          } else if (currentPlaying && !stillPlaying(current.id)) {
            const { showcaseStoppedId, showcaseStoppedAt } = useStore.getState();
            if (failedAt === undefined && showcaseStoppedId === current.id) failed(current.id);
            failedAt = (showcaseStoppedId === current.id ? showcaseStoppedAt : null) ?? failedAt ?? performance.now();
          }
          const queued = useStore.getState().showcaseNextVideo;
          if (queued?.id === next.id && queued.status === "ready") {
            promote = true;
            log(`${nameOf(next.id)} (${next.kind}): player ready in ${seconds(performance.now() - next.chosenAt)} s`);
            break;
          }
          const limit = next.kind === "youtube" ? SHOWCASE_YOUTUBE_LIMIT : SHOWCASE_REPLACE_AFTER;
          const faultExpired = failedAt !== undefined && performance.now() - failedAt >= SHOWCASE_FROZEN_LIMIT;
          if (queued?.status === "failed" || performance.now() - next.chosenAt >= limit ||
              playing >= SHOWCASE_LONGEST || faultExpired) {
            if (next.kind === "youtube") stats.youtubeLate++;
            else stats.directLate++;
            failed(next.id);
            useStore.setState({ showcaseNextVideo: null });
            log(`${nameOf(next.id)} (${next.kind}): ${queued?.status === "failed" ? "player refused playback" : "not ready in time"}, skipped`);
            const other = replaced < 2 && !faultExpired ? spareDirect(current.id, next.id) ?? await pick(true, current.id) : null;
            if (stopped) return;
            if (other) {
              if (failedAt === undefined || performance.now() - failedAt < SHOWCASE_FROZEN_LIMIT) {
                next = other;
                prepare(next);
                replaced++;
                stats.replaced++;
                continue;
              }
              bag.unshift(other.id);
            }
            break;
          }
          if (!extended) { extended = true; stats.extended++; }
          await wait(250);
        }
        if (stopped) return;
        if (!promote) {
          currentPlaying = stillPlaying(current.id);
          if (!currentPlaying) neutral();
          await wait(1000);
          continue;
        }
        const playing = performance.now() - playingSince;
        if (extended && playing > SHOWCASE_STEP && stillPlaying(current.id)) {
          log(`${nameOf(current.id)} kept ${seconds(playing - SHOWCASE_STEP)} s longer for ${nameOf(next.id)}`);
        }
        const previousTrailer: ShowcasePick = current;
        const canRestorePrevious = stillPlaying(previousTrailer.id);
        show(next.id, false);
        current = next;
        // A YouTube trailer shows only once it really plays; the one before stays meanwhile (Background).
        const limit = next.kind === "youtube" ? SHOWCASE_YOUTUBE_LIMIT : SHOWCASE_PROMOTED_DIRECT_LIMIT;
        const shownIn = await until(next.id, limit);
        if (stopped) return;
        log(`${nameOf(next.id)} (${next.kind}): ${shownIn === null ? `not on screen after ${seconds(limit)} s` : `on screen in ${seconds(shownIn)} s`}`);
        currentPlaying = shownIn !== null;
        if (!currentPlaying) {
          discardStart(next);
          if (canRestorePrevious && useStore.getState().showcaseShownId === previousTrailer.id) {
            show(previousTrailer.id, false);
            current = previousTrailer;
            currentPlaying = true;
            replaceImmediately = true;
          } else {
            neutral();
          }
        }
      }
    };

    void trailersLoop().catch((error) => log(`stopped by an error: ${error}`));
    return () => {
      stopped = true;
      cancelPreloads(new Set(), Priority.near, "screensaver-logo");
      for (const [timer, resolve] of timers) { window.clearTimeout(timer); resolve(); }
      timers.clear();
      log(`ended after ${seconds(performance.now() - began)} s: ${stats.shown} games shown, ${stats.extended} trailers kept longer, ` +
        `${stats.replaced} next games replaced, ${stats.youtubeLate} YouTube trailers missed, ${stats.directLate} direct trailers missed, ${stats.skipped} games without a trailer passed over`);
      useStore.setState({ showcaseId: null, showcaseOn: false, showcaseShownId: null, showcaseStoppedId: null, showcaseStoppedAt: null, showcaseNextVideo: null, showcaseStill: false });
    };
  }, [ambient]);
}
function AmbientCaption({ weather }: { weather?: ShellWeather }) {
  const showSeconds = useStore((s) => s.settings?.aster?.showSeconds);
  const locale = useStore((s) => s.settings?.language || undefined);
  const now = useClock(showSeconds ? 1000 : 10_000);
  const timeFormat = useStore((s) => s.settings?.aster?.timeFormat);
  const dateFormat = useStore((s) => s.settings?.aster?.dateFormat);
  // The name on screen is the one of the trailer on screen: the next game waits for its own to start.
  const game = useStore((s) => gameById(s.showcaseShownId));
  const activities = useActivityRows().slice(0, 3);
  return (
    <div className="ambient aster-screen-enter">
      <div className="ambient-meta">
        <time dateTime={dateText(now, "iso")}>{dateText(now, dateFormat, locale)}</time>
        {weather && <span className="ambient-weather" role="img" aria-label={`${weather.temperature}, ${t(weatherConditionName(weather.code))}`}>
          <WeatherMark code={weather.code} isDay={weather.isDay} /><span>{weather.temperature}</span>
        </span>}
      </div>
      <div className="ambient-activities">
        <AnimatePresence>
          {activities.map((entry) => <motion.div key={entry.id} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
            transition={{ duration: .6 }}>
            {entry.title}{entry.secondary && ` · ${entry.secondary}`}
          </motion.div>)}
        </AnimatePresence>
      </div>
      <div className="ambient-clock">
        <time className="ambient-time" dateTime={now.toISOString()}>{timeText(now, timeFormat, showSeconds)}</time>
      </div>
      <div className="ambient-game" aria-label={game?.name}>
        <AnimatePresence mode="wait">
          {game && <motion.div key={game.id} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: .6 }}>
            <Img className="ambient-logo" srcs={game.art.logo} trim decodeBeforeReveal
              fallback={<span className="ambient-title" aria-hidden="true">{game.name}</span>} />
          </motion.div>}
        </AnimatePresence>
      </div>
    </div>
  );
}

/** A view mounted on demand that was left unmounts when its CSS fade-out has ended (the
    visibility step of .view's transition in styles.css), or after this as a fallback when no
    transition runs (a hidden window). It is invisible and inert by then either way. */
const VIEW_LEAVE_FALLBACK_MS = 2000;

/** A view mounted on demand. It is a plain shell view: the .view / .view.is-active CSS fades it in
    and out (never a cut) and hides it with visibility once faded, so nothing of it can stay on screen.
    It stays mounted only for that fade-out, inert and told it is inactive, then unmounts. Each one has
    its own Suspense boundary: a view still loading never hides, freezes or keeps another one. */
/** keepAlive: a tab that is costly to rebuild (a music service, Discord) stays mounted once opened, hidden
 *  and inert while another tab is on screen, so coming back shows it exactly as it was, without reloading. */
function OnDemandView({ selected, lazy = true, keepAlive = false, warm = false, homeLoader, loaderActive = true, children }: {
  selected: boolean;
  lazy?: boolean;
  keepAlive?: boolean;
  warm?: boolean;
  homeLoader?: "default" | "spotify";
  loaderActive?: boolean;
  children: (selected: boolean, setWaiting: (waiting: boolean) => void) => React.ReactNode;
}) {
  const [mounted, setMounted] = useState(selected);
  const [waiting, setWaiting] = useState(true);
  const reduced = useReducedMotion();
  // `warm` (kept-alive views only): mounted ahead of its first opening, hidden and inert like a view left.
  if ((selected || (warm && keepAlive)) && !mounted) setMounted(true);
  useEffect(() => {
    if (selected || !mounted || keepAlive) return;
    const timer = window.setTimeout(() => setMounted(false), VIEW_LEAVE_FALLBACK_MS);
    return () => window.clearTimeout(timer);
  }, [selected, mounted, keepAlive]);
  if (!mounted) return null;
  return <div className={`view${selected ? " is-active" : ""}${lazy ? " is-lazy-view" : ""}`} inert={!selected}
    onTransitionEnd={(event) => {
      if (!keepAlive && !selected && event.target === event.currentTarget && event.propertyName === "visibility") setMounted(false);
    }}>
    <ViewBoundary selected={selected}>
      <Suspense fallback={homeLoader ? null : <div className="aster-tab-page"><AsterLoader variant="block" delay={200} /></div>}>
        {children(selected, setWaiting)}
      </Suspense>
      {homeLoader && <AnimatePresence initial={false}>
        {selected && loaderActive && waiting && <motion.div className="music-home-waiting" exit={{ opacity: 0 }} transition={{ duration: reduced ? .12 : .2, ease: "easeOut" }}>
          {homeLoader === "spotify" ? <AsterListening size="9rem" /> : <AsterLoader variant="block" delay={200} />}
        </motion.div>}
      </AnimatePresence>}
    </ViewBoundary>
  </div>;
}

const keepDownloadsAwake = downloadLease(active => invoke<void>("set_download_activity", { active }));

function DownloadActivity() {
  const rows = useActivityRows();
  const active = rows.some(row => row.kind !== "stremio" && activeDownload(row));
  const downloading = active || rows.some(row => row.kind === "stremio" && activeDownload(row));
  // RS keeps the last known film on screen during an outage. Only renew with recent evidence.
  const confirmed = useEffectEvent(() =>
    active || performance.now() - useCinemaDownloadActivity.getState().confirmedAt < 75_000);
  useEffect(() => downloading ? keepDownloadsAwake(() => confirmed()) : undefined, [downloading]);
  return null;
}

export function App() {
  useEffect(() => isTauri ? syncProviderSpeakerLevels() : undefined, []);
  useEffect(() => isTauri ? watchAsterWebviewAudio() : undefined, []);
  // Spotify's Home and Library load as soon as Spotify is linked, before its tab is opened.
  useEffect(() => { if (isTauri) { watchSpotifySession(); watchYouTubeMusicSession(); } }, []);
  useEffect(() => isTauri ? watchInstalledGameThemes() : undefined, []);
  useEffect(() => isTauri ? watchCinemaDownloadCompletions() : undefined, []);
  useEffect(() => watchCinemaDownloadActivity(), []);
  // What the page is drawn on, written at the start and after every change of screen (a stream, another monitor):
  // sizes come from the viewport, so a wrong one explains small text or lost proportions.
  useEffect(() => {
    if (!isTauri) return;
    let timer = 0;
    let last = "";
    const write = () => {
      const line = `viewport ${innerWidth}x${innerHeight} ratio=${devicePixelRatio} rem=${getComputedStyle(document.documentElement).fontSize} screen=${screen.width}x${screen.height}`;
      if (line === last) return;
      last = line;
      api.log("info", line);
    };
    const later = () => { window.clearTimeout(timer); timer = window.setTimeout(write, 600); };
    write();
    window.addEventListener("resize", later);
    return () => { window.clearTimeout(timer); window.removeEventListener("resize", later); };
  }, []);
  // The log keeps how long each tab's first opening took, from the press to the second frame after it.
  useEffect(() => isTauri ? useStore.subscribe((state, previous) => {
    if (state.view === previous.view) return;
    const started = performance.now();
    requestAnimationFrame(() => requestAnimationFrame(() => startupMark(`tab-first-open ${state.view}`, started, "ok")));
  }) : undefined, []);
  const [dashboard, setDashboard] = useState(false);
  const [dashboardPresent, setDashboardPresent] = useState(false);
  const previousPopupFocus = useRef<HTMLElement | null>(null);
  const [controlCenterTarget, setControlCenterTarget] = useState<HTMLElement>();
  const [dashboardReady, setDashboardReady] = useState(true);
  const promotion = useRef<HTMLElement | undefined>(undefined);
  const holdingCenter = dashboard && !dashboardReady && !!controlCenterTarget;
  // Keep the portal on its own surface until the native handoff succeeds.
  // The pending dashboard and its outgoing popup must not respond to the same press.
  useLayoutEffect(() => {
    if (!holdingCenter || !controlCenterTarget || promotion.current !== controlCenterTarget) return;
    const body = controlCenterTarget.ownerDocument.body;
    const previous = body.inert;
    body.inert = true;
    return () => { body.inert = previous; };
  }, [controlCenterTarget, holdingCenter]);
  const [dashboardEntry, setDashboardEntry] = useState<{ fromAster: boolean; trace?: DashboardTrace }>({ fromAster: false });
  const [asterDashboardFrame, setAsterDashboardFrame] = useState<AsterDashboardFrame | null>(null);
  const [youtubeDashboardFrame, setYouTubeDashboardFrame] = useState<AsterDashboardFrame | null>(null);
  const dashboardOpen = useRef(false);
  dashboardOpen.current = dashboard;
  const centerOverDashboard = useStore((s) => s.centerOverDashboard);
  // A second hold over the panel is one trip back to the original screen.
  // Keep the dashboard covered until the last frame of the panel has left.
  const returningPanel = useRef(false);
  const [uncovering, setUncovering] = useState(false);
  const [returnAfterPanel, setReturnAfterPanel] = useState(false);
  const resetPanelReturn = useCallback(() => {
    returningPanel.current = false;
    setUncovering(false);
    setReturnAfterPanel(false);
  }, []);
  // Native thumbnails sit above the WebView. Follow the actual Center fade
  // until exit completes, including B, short Home and a reversal.
  useLayoutEffect(() => {
    if (dashboard && centerOverDashboard) setUncovering(true);
  }, [dashboard, centerOverDashboard]);
  const panelExited = useCallback(() => {
    if (!dashboardOpen.current || useStore.getState().centerOverDashboard) return;
    setUncovering(false);
    if (returningPanel.current) setReturnAfterPanel(true);
  }, []);
  useLayoutEffect(() => { if (!dashboard) resetPanelReturn(); }, [dashboard, resetPanelReturn]);
  useEffect(() => { if (!dashboard) useStore.setState({ centerOverDashboard: false }); }, [dashboard]);
  // Keep the entire page suspended until the last frame, even when Home is
  // pressed again partway through the exit. Never cancel a pending edit.
  useLayoutEffect(() => {
    document.documentElement.toggleAttribute("data-window-manager", dashboardPresent);
    if (!dashboardPresent) {
      const field = previousPopupFocus.current;
      previousPopupFocus.current = null;
      if (field?.isConnected && !field.closest("[inert]") && field.getClientRects().length)
        field.focus({ preventScroll: true });
    }
    return () => document.documentElement.removeAttribute("data-window-manager");
  }, [dashboardPresent]);
  // The Control Center over the window manager ran an action that leaves both (a game, Power off): the
  // window manager closes too instead of staying open under nothing.
  useEffect(() => useStore.subscribe((state, previous) => {
    if (dashboardOpen.current && previous.centerOverDashboard && previous.overlay === "menu" && state.overlay !== "menu") {
      setDashboard(false);
    }
  }), []);
  const [navigationOpen, setNavigationOpen] = useState(false);
  const [navigationClosing, setNavigationClosing] = useState(false);
  const [incomingCall, setIncomingCall] = useState(false);
  const discordMusicHold = useDiscordMusicHold(incomingCall);
  const noticesVisible = useNotifications((s) => s.banners.length > 0);
  const [renderedNotices, setRenderedNotices] = useState(false);
  const youtubePreview = useMemo(() => dashboard && youtubeDashboardFrame && !noticesVisible && !incomingCall && !renderedNotices ? {
    x: youtubeDashboardFrame.left, y: youtubeDashboardFrame.top, width: youtubeDashboardFrame.width, height: youtubeDashboardFrame.height,
  } : undefined, [dashboard, youtubeDashboardFrame, noticesVisible, incomingCall, renderedNotices]);
  const navigationOnScreen = useRef(false);
  const selectedSection = useRef<typeof view | null>(null);
  const shellGuideActive = useRef(false);
  const navigationWaiters = useRef<(() => void)[]>([]);
  const waitForNavigation = useCallback(() => {
    if (!navigationOnScreen.current) return;
    setNavigationClosing(true);
    setNavigationOpen(false);
    return new Promise<void>((ready) => navigationWaiters.current.push(ready));
  }, []);
  useEffect(() => {
    // In the browser preview the window manager opens on sample windows (`aster-web-dashboard`).
    if (!isTauri && !import.meta.env.DEV) return;
    let live = true;
    let opening = false;
    const openDashboard = async (payload: number | null) => {
      const s = useStore.getState();
      if (!live || !s.loaded || s.updating) {
        if (payload != null) await restoreGuide(false, payload).catch(() => {});
        return;
      }
      if (promotion.current && (payload == null || promotion.current === controlCenterWindowTarget())) return;
      // Home held again with the window manager open: back to what was in front.
      if (payload == null && dashboardOpen.current) {
        if (returningPanel.current) return;
        if (s.centerOverDashboard) {
          returningPanel.current = true;
          flushSync(() => {
            setUncovering(true);
            useStore.setState({ centerOverDashboard: false });
          });
        } else window.dispatchEvent(new Event("aster-dashboard-leave"));
        return;
      }
      if (opening) return;
      opening = true;
      const trace = { id: Date.now(), started: performance.now() };
      logDashboard(trace, "event", payload == null ? "from=aster" : "from=external");
      const navigation = waitForNavigation();
      if (navigation) await navigation;
      opening = false;
      if (!live || useStore.getState().updating) {
        if (payload != null) await restoreGuide(false, payload).catch(() => {});
        return;
      }
      if (payload != null && controlCenterWindowTarget() && !ownsControlCenterWindow(payload)) return;
      const popup = payload == null ? undefined : controlCenterWindowTarget();
      promotion.current = popup;
      flushSync(() => {
        closeMusicStage();
        markNativeGuidePresentation();
        setAsterDashboardFrame(null);
        setDashboardEntry({ fromAster: payload == null, trace });
        setDashboardReady(payload == null);
        const focus = document.activeElement;
        if (!previousPopupFocus.current && focus instanceof HTMLElement && focus.closest('[role="dialog"], [role="alertdialog"], dialog, .aster-inline-keyboard'))
          previousPopupFocus.current = focus;
        setDashboardPresent(true);
        setDashboard(true);
        useStore.setState({ overlay: "menu", gameMenu: null });
      });
      logDashboard(trace, "mounted");
      if (payload == null) return setDashboardReady(true);
      const presented = await presentGuide(payload).catch(() => false);
      if (promotion.current !== popup) return;
      promotion.current = undefined;
      const current = controlCenterWindowTarget();
      if (current && current !== popup) {
        if (live) setDashboard(false);
        return;
      }
      if (presented && popup) clearControlCenterWindow(payload);
      logDashboard(trace, "foreground", `ready=${presented}`);
      if (!live) return;
      // Aster is in front now, under the live picture of what was: the previews can be laid out.
      if (presented) setDashboardReady(true);
      else if (dashboardOpen.current) {
        setDashboard(false);
        // Not the overlay of before: if it was the Control Center's own, it came back empty, holding the pad.
        if (!popup || !ownsControlCenterWindow(payload)) {
          useStore.setState({ overlay: s.overlay === "menu" ? null : s.overlay });
        }
      }
    };
    const fallback = () => { void openDashboard(null); };
    window.addEventListener("aster-web-dashboard", fallback);
    const listening = !isTauri ? Promise.resolve(() => {})
      : import("@tauri-apps/api/event").then(({listen}) => listen<number | null>("aster-dashboard", ({payload}) => openDashboard(payload)));
    return () => {
      live = false;
      window.removeEventListener("aster-web-dashboard", fallback);
      void listening.then(remove => remove());
    };
  }, [waitForNavigation]);
  // An app or a link opened in Gaming Mode: Aster's screen leaves to the left while the new
  // window's live picture enters from the right (window_swipe.rs), on the same curve and duration.
  useEffect(() => {
    if (!isTauri) return;
    const listening = import("@tauri-apps/api/event").then(({ listen }) => listen<number | null>("aster:swipe", ({ payload }) => {
      const root = document.querySelector<HTMLElement>(".app");
      if (!root) return;
      const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      if (payload == null || reduced) { root.style.transition = ""; root.style.transform = ""; return; }
      root.style.transition = `transform ${payload}ms cubic-bezier(.2, .8, .2, 1)`;
      root.style.transform = "translateX(-100%)";
    }));
    return () => { void listening.then((remove) => remove()); };
  }, []);
  // Set before anything below renders; the key then remounts the interface in the new language.
  const languageSetting = useStore((s) => s.settings?.language ?? "");
  // A language loaded on demand switches when its strings arrive; until then the current one stays.
  const [languageArrived, setLanguageArrived] = useState(0);
  useEffect(() => {
    if (languageReady(languageSetting)) return;
    let live = true;
    void loadLanguage(languageSetting).then(() => { if (live) setLanguageArrived((n) => n + 1); });
    return () => { live = false; };
  }, [languageSetting]);
  const lang = useMemo(() => setLanguage(languageSetting), [languageSetting, languageArrived]);
  const weather = useShellWeather();
  const view = useStore((s) => s.view);
  const loaded = useStore((s) => s.loaded);
  const emulationLoading = useStore((s) => !!s.emulationLoadingCount);
  const textEntry = useTextEntryActive();
  const [startupError, setStartupError] = useState("");
  const [startupServicesReady, setStartupServicesReady] = useState(false);
  const [welcomePhase, setWelcomePhase] = useState<"waiting" | "diving" | "leaving" | "finished">("waiting");
  const welcomeSurface = useRef<HTMLDivElement>(null);
  const [welcomeStart, setWelcomeStart] = useState<number | null>(null);
  const welcomeReady = useRef(false);
  useEffect(() => {
    let active = true;
    let frame = 0;
    const start = () => {
      if (!active || frame) return;
      // The WebView is created hidden. Give its visible, fullscreen viewport one paint before
      // mounting the animation, so its opening pose and sound never play behind sign-in.
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => {
          flushSync(() => setWelcomeStart(performance.now()));
          startupMark("welcome-motion-start");
        });
      });
    };
    const listening = isTauri ? import("@tauri-apps/api/event").then(({ listen }) =>
      listen("aster:startup-visible", start)) : undefined;
    if (listening) void listening.then(async () => {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      if (await getCurrentWindow().isVisible()) start();
    }).catch(start);
    else start();
    return () => {
      active = false;
      cancelAnimationFrame(frame);
      void listening?.then((unlisten) => unlisten()).catch(() => {});
    };
  }, []);
  const introPlaying = useHomeIntroPlaying();
  const navigationGuidePending = useGuidePending("navigation");
  const controlCenterGuidePending = useGuidePending("control-center");
  const windowDashboardGuidePending = useGuidePending("window-dashboard");
  const newsReaderOpen = useNewsReaderOpen();
  const detailsId = useStore((s) => s.detailsId);
  const mediaFromHome = useStore((s) => s.mediaFromHome);
  const mediaFolderId = useStore((s) => s.mediaFolderId);
  const overlay = useStore((s) => s.overlay);
  const cinemaPlayerOpen = useCinemaPlayerOpen();
  const musicFullscreen = useMusic((s) => s.fullscreen);
  const youtubeSiteOpen = useStore((state) => state.youtubeSiteOpen);
  const youtubeSiteBackground = useStore((state) => state.youtubeSiteBackground);
  const youtubeInFront = youtubeSiteOpen && !youtubeSiteBackground;
  useEffect(() => { holdSiteMusic(youtubeSiteOpen); }, [youtubeSiteOpen]);
  const youtubeSuspended = !youtubeInFront || dashboard || overlay !== null || navigationOpen || navigationClosing;
  const menuGame = useStore((s) => s.gameMenu ? s.games.find((game) => game.id === s.gameMenu?.id) ?? s.gameMenu : null);
  const prefs = useStore((s) => s.settings?.aster);
  // The intro paints before settings load: remember the last theme so a light install never flashes dark.
  const introTheme = prefs?.theme ?? (() => { try { return localStorage.getItem("aster-theme"); } catch { return null; } })() ?? "dark";
  useEffect(() => { if (prefs?.theme) try { localStorage.setItem("aster-theme", prefs.theme); } catch { /* storage unavailable */ } }, [prefs?.theme]);
  const gamingActive = useRuntimeMode((state) => state.mode?.active);
  useEffect(() => {
    if (gamingActive === undefined) return;
    configureGamingCursor(gamingActive, prefs?.gamingCursorAutoHide !== false, prefs?.gamingCursorDelay ?? 250);
  }, [gamingActive, prefs?.gamingCursorAutoHide, prefs?.gamingCursorDelay]);
  const sources = useStore((s) => s.settings?.sources);
  const accounts = useStore((s) => s.accounts);
  const links = useServiceLinks();
  const accent = useInterfaceAccent();
  const custom = prefs?.tabs?.find((tab) => view === `custom:${tab.id}`);
  const gameRunning = useStore((s) => gamesRunning(s).length > 0);
  const idle = usePageHidden(gameRunning && overlay !== "menu");
  const launching = useStore((s) => s.launching);
  // While a game is in front Aster keeps a plain sheet over its scene: the Control Center then opens
  // and closes straight over the game. The sheet goes, fading, only when Aster itself is back in front.
  const gameVeil = useStore((s) => s.gameVeil);
  useEffect(() => {
    // A launch raises its curtain in this same window: the sheet must never sit over it.
    if (launching) useStore.setState({ gameVeil: false });
    else if (overlay === "menu" && gameVeil) return;
    else if (idle && gameRunning) useStore.setState({ gameVeil: true });
    // hasFocus, asked now: right after the panel closes `idle` still holds the answer it gave while the panel was open.
    else if (gameVeil && (!gameRunning || (!idle && document.hasFocus()))) {
      // Keep the fallback opaque through the final animation, including over a non-game app.
      const id = window.setTimeout(() => {
        if (useStore.getState().overlay !== "menu" && (!gameRunning || document.hasFocus())) useStore.setState({ gameVeil: false });
      }, controlCenterTarget || document.querySelector(".cc-fullscreen") ? 400 : 0);
      return () => window.clearTimeout(id);
    }
  }, [idle, gameRunning, launching, overlay, gameVeil, controlCenterTarget]);
  const showingLaunch = !!launching && !prefs?.gameMedia?.[launching.id]?.curtain?.hidden;
  const setupStep = useStore((s) => s.setupStep);
  const setup = setupStep !== null;
  useEffect(() => {
    if (!setup) return;
    closeMusicStage();
    if (dashboardOpen.current) {
      setDashboard(false);
      void restoreGuide(false).catch(() => {});
    }
  }, [setup]);
  const hasGames = useStore((s) => s.games.some((g) => !g.hidden && isGame(g)) || Object.keys(s.installs).length > 0);
  const updateState = useStore((s) => s.updating !== null ? "running"
    : s.updateOffer !== null && s.setupStep === null && s.launching === null && gamesRunning(s).length === 0 ? "offer" : null);
  const updateShown = updateState !== null;
  const license = useSteamLicense();
  const ambientReady = loaded && welcomePhase === "finished" && !startupError && !setup;
  const watchingTrailer = useStore((s) => s.watching);
  const emulationSetupOpen = useStore((s) => !!s.emulationSetupCount);
  // Andrea, 11 Dec: from every tab and every game page, except while a film or a series plays (Stremio, or a local
  // file from its downloads), with music full screen, the window manager or the Control Center open, and during
  // the onboarding (ambientReady) or an emulation setup: moments of waiting where something could break.
  // A notice neither ends it nor puts it off (Andrea, 23 Dec): it shows over it. A ringing call still does.
  const ambientAllowed = !idle && !gameRunning && prefs?.ambient !== false && !overlay && !dashboard &&
    !navigationOpen && !navigationClosing && !navigationGuidePending && !controlCenterGuidePending && !incomingCall &&
    !musicFullscreen && !launching && !license.request && hasGames && !updateShown && !youtubeInFront &&
    !cinemaPlayerOpen && !watchingTrailer && !emulationSetupOpen;
  const ambientInterrupted = setup || emulationSetupOpen || emulationLoading || newsReaderOpen || !!menuGame || !!license.request;
  const ambient = useAmbient(ambientReady, ambientAllowed, (prefs?.ambientSeconds ?? AMBIENT_AFTER / 1000) * 1000, ambientInterrupted);
  useShowcase(ambient);
  const warm = useWarmTabs(ambientReady && !gameRunning && !idle && !launching && !updateShown);
  const emulationAvailable = useStore(hasEmulatedGames);
  useEffect(() => {
    if (!loaded || !startupServicesReady) return;
    const order = tabOrder();
    if (!order.includes(view) && !mediaFromHome && !(view === "home" && navigationGuidePending)) {
      useStore.setState({ view: order[0], detailsId: null, detailsBackToSearch: false });
    }
  }, [view, prefs, sources, accounts, links, mediaFromHome, loaded, startupServicesReady, navigationGuidePending, emulationAvailable]);

  useEffect(() => {
    let mainFocused = document.hasFocus();
    let nativeHomeAt = -Infinity;
    const handleHome = () => {
      if (dashboardOpen.current && promotion.current) return;
      // The Home composing itself after setup takes no input at all, the guide button included.
      if (homeIntroPlaying() || shellGuideActive.current || textEntryBlocksHome()) return;
      const state = useStore.getState();
      if (!state.loaded || !state.settings || state.updating || state.setupStep !== null || state.emulationLoadingCount) return;
      if (returningPanel.current || reversePanelExit()) return;
      sound.open();
      if (useStore.getState().gameMenu) useStore.setState({ gameMenu: null });
      // The Control Center opens in its own window, as from Home (request 103); inside Aster's
      // window only when that window cannot be had.
      const openPanel = () => {
        // Home that the native side sent without a ticket already found a presentation open: asking it
        // again would only send Home back here.
        if (!isTauri || performance.now() - nativeHomeAt < 1500) return void useStore.setState({ overlay: "menu" });
        void invoke<boolean>("guide_open_panel").catch(() => false).then((requested) => {
          const current = useStore.getState();
          if (!requested && current.overlay !== "menu" && !current.emulationLoadingCount && !textEntryBlocksHome()) useStore.setState({ overlay: "menu" });
        });
      };
      // Home over the window manager: the Control Center comes over it, and Home again goes back to it.
      if (dashboardOpen.current) {
        useStore.setState({ centerOverDashboard: !state.centerOverDashboard });
        return;
      }
      if (state.overlay === "menu") {
        if (requestControlCenterWindowClose(true)) return;
        const exit = beginGuideExit();
        if (!exit) return;
        void exit.restore(true).catch(() => false).then(async (restored) => {
          // As with B: a game that won't come back in front must not hold the panel open.
          if (!exit.current()) return;
          if (!restored) {
            toast(t("Could not return to the game"), "warn");
            await exit.release();
          }
          if (exit.current() && useStore.getState().overlay === "menu") {
            setDashboard(false);
            closePanelOverlay();
          }
        }).finally(exit.finish);
      } else {
        openPanel();
      }
    };
    setHomeHandler(() => {
      const navigation = waitForNavigation();
      if (navigation) void navigation.then(handleHome);
      else handleHome();
    });
    startInput();
    requestIdleCallback(() => warmUpSound());
    setBackgroundInput(() => {
      const state = useStore.getState();
      return state.youtubeSiteOpen && !state.youtubeSiteBackground && state.overlay !== "menu"
        ? mainFocused : state.overlay === "menu" || padIsFree();
    });
    // The native presentation keeps Aster topmost and holds the game's foreground until it is
    // restored. Panel exits that don't go through restoreGuide (a widget that opens a tab, a launch,
    // Settings) must still release it: left behind, the game keeps the pad under a stale panel, its
    // launch curtain never hands over and switching back to it fails.
    // E94: the panel's sounds are heard from its first move, even after a game stopped the sound engine.
    const wakePanelSound = useStore.subscribe((state, previous) => { if (state.overlay === "menu" && previous.overlay !== "menu") wakeSound(); });
    const releaseGuide = isTauri ? useStore.subscribe((state, previous) => {
      if (previous.overlay === "menu" && state.overlay !== "menu" && !handlingPanelExit() && !requestControlCenterWindowClose(false)) {
        void restoreGuide(false).catch(() => {});
      }
    }) : undefined;
    if (isTauri) import("@tauri-apps/api/window").then(({ getCurrentWindow }) => getCurrentWindow().setFocus()).catch(() => {});
    const off = wireEvents();
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    let unlistenClose: (() => void) | undefined;
    const mainFocusListener = isTauri ? import("@tauri-apps/api/window").then(async ({ getCurrentWindow }) => {
      const main = getCurrentWindow();
      mainFocused = await main.isFocused();
      return main.onFocusChanged(({ payload }) => { mainFocused = payload; if (payload) asterFocused(); });
    }) : undefined;
    if (isTauri) void import("@tauri-apps/api/window").then(({ getCurrentWindow }) =>
      getCurrentWindow().onCloseRequested(async event => {
        event.preventDefault();
        try {
          await flushSettings();
          await api.powerAction("quit");
        } catch (error) { toast(errorText(error), "warn"); }
      })
    ).then(remove => { if (cancelled) remove(); else unlistenClose = remove; }).catch(() => {});
    const removePadListener = isTauri ? syncNativePadIdentity("main", (snapshot) => {
      const powerChanges = controllersChanged(snapshot);
      for (const pad of applyControllerBatteries(snapshot, nativePadProfile)) {
        // Connecting or unplugging at low charge already shows the red meter, silently, in the pad banner.
        if (powerChanges.has(pad.id)) continue;
        const number = pad.player;
        const name = pad.name ? t("Controller {number}, {device}", { number, device: pad.name }) : t("Controller {number}", { number });
        notify({ key: "Controller battery is low" }, "warn", "system", false,
          { brand: "battery", detail: name, eventId: `controller-battery:${pad.id}:${snapshot.sequence}` });
      }
    }) : undefined;
    let guideTicket: number | null = null;
    let visibleTicket: number | null = null;
    let closeOnReady: number | null = null;
    if (isTauri) void import("@tauri-apps/api/event").then(({ listen }) => listen<number | null | { windowsKey: number | null } | { closeTicket: number } | { lostTicket: number }>("aster-guide", async ({ payload: event }) => {
      if (event && typeof event === "object" && "lostTicket" in event) {
        const ticket = event.lostTicket;
        if (cancelled || !ownsControlCenterWindow(ticket)) return;
        if (guideTicket === ticket) guideTicket = null;
        if (visibleTicket === ticket) visibleTicket = null;
        if (closeOnReady === ticket) closeOnReady = null;
        flushSync(() => {
          if (!dashboardOpen.current) closePanelOverlay();
          clearControlCenterWindow(ticket);
        });
        return;
      }
      if (event && typeof event === "object" && "closeTicket" in event) {
        // This is an explicit close, never a toggle that could reopen another screen.
        if (cancelled || useStore.getState().overlay !== "menu") return;
        if (guideTicket === event.closeTicket) closeOnReady = event.closeTicket;
        else if (visibleTicket === event.closeTicket && !handlingPanelExit()) handleHome();
        return;
      }
      const windowsKey = typeof event === "object" && event !== null;
      const payload = windowsKey ? event.windowsKey : event;
      if (cancelled) return;
      // Opened over Aster itself (request 103): Aster's own screen stays under the panel's veil,
      // so the sheet that hides Aster while a game is in front must not come on.
      const overAster = document.hasFocus();
      const state = useStore.getState();
      if (!state.loaded || !state.settings || state.updating || state.setupStep !== null || state.emulationLoadingCount ||
          homeIntroPlaying() || shellGuideActive.current || textEntryBlocksHome()) {
        if (payload != null) void restoreGuide(false, payload).catch(() => {});
        return;
      }
      if (payload == null) {
        nativeHomeAt = performance.now();
        return homeFromNative(windowsKey);
      }
      // Home over the window manager: Aster is already in front, so the native side asked for a new
      // presentation. Presenting it put the veil over Aster's own card (Aster vanished from the window
      // manager) and left the Control Center hidden under it, so closing seemed late. Drop that request
      // and do what Home does there from the WebView: the Control Center comes over the window manager.
      if (dashboardOpen.current || (overAster && state.overlay === "menu")) {
        if (!await restoreGuide(false, payload).catch(() => false)) return;
        if (cancelled) return;
        nativeHomeAt = performance.now();
        return homeFromNative(windowsKey);
      }
      const navigation = waitForNavigation();
      if (navigation) await navigation;
      if (cancelled || useStore.getState().updating || useStore.getState().emulationLoadingCount || textEntryBlocksHome()) {
        void restoreGuide(false, payload).catch(() => {});
        return;
      }

      markNativeGuidePresentation(windowsKey);
      markControlCenterRequest("home");
      guideTicket = payload;
      visibleTicket = closeOnReady = null;
      // Cover Home before a fullscreen game can minimize and expose the main window.
      let target: HTMLElement | undefined;
      if (!overAster) {
        target = await makeControlCenterWindow(payload, () => {
          if (cancelled) return;
          setControlCenterTarget(current => current === target ? undefined : current);
          // pagehide can beat the native lostTicket event. The child has already been
          // removed, so a generic release here could dismiss the next Home press.
          if (visibleTicket === payload && !dashboardOpen.current && !ownsControlCenterWindow(payload)
              && useStore.getState().overlay === "menu") {
            visibleTicket = null;
            closePanelOverlay();
            void restoreGuide(false, payload).catch(() => {});
          }
        }, () => !!target && dashboardOpen.current && promotion.current === target).catch(() => {
          api.log("warn", "[ui] control center popup unavailable, using the main window");
          return undefined;
        });
      }
      markControlCenterStep(target ? "popup-ready" : "no-popup");
      if (cancelled || guideTicket !== payload || useStore.getState().updating || useStore.getState().emulationLoadingCount || textEntryBlocksHome()) {
        clearControlCenterWindow(payload);
        void restoreGuide(false, payload).catch(() => {});
        return;
      }
      flushSync(() => {
        setControlCenterTarget(target);
        useStore.setState({ overlay: "menu", gameMenu: null, ...(!overAster ? { gameVeil: true } : {}) });
      });
      let presented = target
        ? await invoke<Parameters<typeof controlCenterPresented>[1]>("guide_present", { requestId: payload, detached: true }).catch(() => false)
        : await presentGuide(payload).catch(() => false);
      if (target && presented) {
        await controlCenterPresented(target, presented);
        // Waiting for the child's viewport can itself end in a close or a switch
        // to the window manager. Never treat a completed wait as proof of visibility.
        if (!ownsControlCenterWindow(payload) || dashboardOpen.current || useStore.getState().overlay !== "menu") {
          if (guideTicket === payload) guideTicket = closeOnReady = null;
          return;
        }
      }
      if (target && !presented && !cancelled && guideTicket === payload && useStore.getState().overlay === "menu") {
        api.log("warn", "[ui] control center trace popup refused by guide_present: falling back inside Aster's window");
        markControlCenterRequest("home-fallback");
        flushSync(() => { clearControlCenterWindow(payload); useStore.setState({ gameVeil: true }); });
        presented = await presentGuide(payload).catch(() => false);
      }
      if (cancelled || guideTicket !== payload) return;
      guideTicket = null;
      visibleTicket = presented ? payload : null;
      if (presented && closeOnReady === payload && useStore.getState().overlay === "menu" && !handlingPanelExit()) {
        closeOnReady = null;
        handleHome();
      }
      if (!presented && !dashboardOpen.current && useStore.getState().overlay === "menu") {
        closePanelOverlay();
        void restoreGuide(false, payload).catch(() => {});
      }
    })).then((remove) => { if (cancelled) remove(); else unlisten = remove; }).catch(() => {});
    // Gaming Mode opens on the same Aster animation as any other start: one seamless arrival after sign-in.
    const modeListener = isTauri ? import("@tauri-apps/api/event").then(({ listen }) =>
      listen<boolean>("aster:gaming-mode", ({ payload }) => { if (!cancelled) publishRuntimeMode(payload); }))
      : Promise.resolve(() => {});
    const gamingMode = measureStartup("gaming-mode-status", () => modeListener.then(refreshRuntimeMode));
    const refreshModeOnFocus = () => { void refreshRuntimeMode().catch(() => {}); };
    const refreshMusicAccounts = () => Promise.allSettled([spotifyConnectStatus(), spotifyProfileStatus(), spotifyWebStatus(), youtubeMusicStatus()]);
    // Window activation can coincide with the first frame over a game. Let it paint
    // before contacting four music services. Ignore transient focus on the way back.
    let focusRefresh = 0;
    const scheduleRefresh = () => {
      window.clearTimeout(focusRefresh);
      focusRefresh = window.setTimeout(() => {
        if (cancelled || !document.hasFocus()) return;
        refreshModeOnFocus();
        void refreshMusicAccounts();
      }, useStore.getState().overlay === "menu" || useStore.getState().gameVeil ? 420 : 60);
    };
    window.addEventListener("focus", scheduleRefresh);
    void Promise.allSettled([
      measureStartup("stremio-status", stremioStatus),
      measureStartup("music-status", refreshMusicAccounts),
      gamingMode,
    ]).then(() => {
      if (cancelled) return;
      startupMark("services-ready");
      setStartupServicesReady(true);
    });
    boot().catch((e) => {
      if (cancelled) return;
      startupMark("boot-error");
      setStartupError(errorText(e) || String(e));
    });
    return () => {
      cancelled = true;
      window.clearTimeout(focusRefresh);
      window.removeEventListener("focus", scheduleRefresh);
      void modeListener.then(remove => remove(), () => {});
      void mainFocusListener?.then(remove => remove(), () => {});
      off(); releaseGuide?.(); wakePanelSound(); unlisten?.(); unlistenClose?.(); removePadListener?.();
      clearControlCenterWindow();
    };
  }, [waitForNavigation]);

  useEffect(() => {
    if (welcomePhase !== "waiting" || startupError || !startupServicesReady || (!loaded && !setup)) return;
    if (welcomeStart === null) return;
    startupMark("welcome-ready");
    welcomeReady.current = true;
    const reducedIntro = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const duration = reducedIntro ? 650 : INTRO_DURATION + 500;
    const timeout = window.setTimeout(() => setWelcomePhase(reducedIntro || setup || updateShown ? "leaving" : "diving"),
      Math.max(0, duration - (performance.now() - welcomeStart)));
    return () => window.clearTimeout(timeout);
  }, [loaded, setup, startupServicesReady, startupError, welcomeStart, welcomePhase, updateShown]);
  // The screen is already composed behind the welcome. Borrow just the pupil
  // expansion from setup, without restarting its menu, notes or first-run state.
  useLayoutEffect(() => {
    if (welcomePhase !== "diving") return;
    const welcome = welcomeSurface.current;
    const finish = () => setWelcomePhase("leaving");
    const pupil = introPupil(welcome?.querySelector(".aster-eye-pupil") ?? null);
    if (!welcome || !pupil || startupError || setup || updateShown || matchMedia("(prefers-reduced-motion: reduce)").matches) {
      finish();
      return;
    }
    return diveIntoEye(welcome.querySelector(".startup-welcome-message"), welcome.querySelector(".home-intro-veil"), pupil, finish);
  }, [welcomePhase, startupError, setup, updateShown]);
  useEffect(() => {
    if (welcomePhase === "finished") { startupMark("welcome-finished"); controllerNoticesReady(); }
    if (welcomePhase !== "leaving") return;
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const timeout = window.setTimeout(() => setWelcomePhase("finished"), reduced ? 0 : 720);
    return () => window.clearTimeout(timeout);
  }, [welcomePhase]);
  const welcomeVisible = !updateShown && (welcomePhase !== "finished" || !!startupError);
  useInput((action, repeat) => {
    if (startupError && action === "a") window.location.reload();
    // Once Home is ready behind it, any press ends the welcome early with its usual fade.
    else if (!startupError && !repeat && welcomeReady.current && welcomePhase === "waiting") setWelcomePhase("leaving");
    return "silent";
  }, Layer.update + 5, welcomeVisible);

  const padHaptics = useStore((s) => s.settings?.aster?.padHaptics !== false);
  useEffect(() => { setPadHaptics(padHaptics); }, [padHaptics]);
  useEffect(() => {
    document.documentElement.style.setProperty("--accent", accent);
    updateRuntimeIcon(accent);
    // Andrea, 14 Dec: the DualSense light bar takes the accent colour, the automatic one too, as it changes.
    setPadLight(accent);
  }, [accent]);

  // Emulator updates run in the background from the start: their RS menu rows follow them from here.
  useEffect(() => { if (isTauri) void import("./emulatorUpdates").then(({ followEmulatorUpdates }) => followEmulatorUpdates()); }, []);
  // Andrea, 14 Dec: Texture Pack downloads the last session left halfway go on by themselves, once the
  // library is there to say which game each one is for.
  useEffect(() => {
    if (!isTauri || !loaded) return;
    const timer = window.setTimeout(() => { void import("./emulator").then(({ resumeTexturePacks }) => resumeTexturePacks()); }, 8_000);
    return () => window.clearTimeout(timer);
  }, [loaded]);

  // Andrea, 14 Dec: in Gaming Mode the volume somebody changes (the keyboard's keys, a headset, an app) is shown
  // as a notice in the chosen theme. The backend never reports what Aster's own sliders write.
  useEffect(() => {
    if (!isTauri) return;
    const event = Promise.all([import("@tauri-apps/api/event"), import("./notifications")]).then(([{ listen }, { notifyVolume }]) =>
      listen<{ level: number; muted: boolean }>("aster-volume", ({ payload }) => notifyVolume(payload.level, payload.muted)));
    return () => { void event.then((off) => off(), () => {}); };
  }, []);

  // A headset unplugged or plugged in, a default output changed in Windows: the music mix, the speaker
  // layout and the soundtrack follow it as they do when the output is picked in Aster.
  useEffect(() => {
    if (!isTauri) return;
    const event = Promise.all([import("@tauri-apps/api/event"), import("./interfaceMusic")]).then(([{ listen }, { AUDIO_ENDPOINT_CHANGE }]) =>
      listen("aster-audio-endpoint", () => window.dispatchEvent(new Event(AUDIO_ENDPOINT_CHANGE))));
    return () => { void event.then((off) => off(), () => {}); };
  }, []);

  useEffect(() => {
    if (!isTauri) return;
    const event = import("@tauri-apps/api/event").then(({ listen }) =>
      listen<boolean>("aster:steam-guide-conflict", ({ payload }) => {
        toast({ key: payload
          ? "If Home opens Steam, turn off “Guide button focuses Steam” in Steam › Settings › Controller."
          : "Steam took focus when you pressed Home. You can change the Home shortcut in Aster › Settings › System." }, "warn");
      }));
    return () => { void event.then((off) => off(), () => {}); };
  }, []);

  const viewActive =!detailsId && !overlay && !musicFullscreen && !menuGame && !youtubeInFront;
  useFocusedTileAccent(view, viewActive && ["apps", "music", "spotify", "youtubeMusic", "streaming"].includes(view));
  const navigationAvailable = loaded && !setup && !launching && !license.request && !updateShown && !welcomeVisible &&
    !introPlaying && !cinemaPlayerOpen && !newsReaderOpen && !incomingCall && !emulationLoading && !textEntry;
  const shellShortcuts = navigationAvailable && viewActive;
  const guidesReady = shellShortcuts && !dashboard && !navigationOpen && !navigationClosing;
  const navigationGuideVisible = guidesReady && view === "home" && navigationGuidePending;
  const controlCenterGuideVisible = guidesReady && !navigationGuidePending && controlCenterGuidePending;
  const windowDashboardGuideVisible = guidesReady && !navigationGuidePending && !controlCenterGuidePending && windowDashboardGuidePending;
  const shellGuide = navigationGuideVisible || controlCenterGuideVisible || windowDashboardGuideVisible;
  shellGuideActive.current = shellGuide;
  const controlCenterShortcut = loaded && !setup && !welcomeVisible && !introPlaying && !updateShown && overlay !== "menu" &&
    !shellGuide && !controlCenterGuidePending && !emulationLoading && !textEntry;
  // Long Home is the way out of any active screen. Short Home still checks
  // the current editor, setup step and tutorial before opening the Control Center.
  const guideInputAvailable = loaded && !welcomeVisible && !introPlaying && !updateShown;
  const mainSurface = useRef<HTMLDivElement>(null);
  const bootSurfaceReady = welcomePhase === "finished" && !startupError && !updateShown && !launching && !ambient &&
    (setup ? overlay !== "menu" : navigationAvailable && viewActive);
  const startupSurface = updateShown ? (updateState === "running" ? null : "boot-update-offer")
    : startupError ? "boot-error" : bootSurfaceReady ? setupStep ?? view : null;
  useShellBootUsable(startupSurface === "boot-error" ? welcomeSurface : mainSurface, startupSurface);
  useEffect(() => {
    configureHomeShortcut(prefs?.homeShortcut);
    if (isTauri) void invoke("guide_set_input_available", {
      available: guideInputAvailable, homeShortcut: prefs?.homeShortcut ?? 0,
    }).catch(() => {});
  }, [guideInputAvailable, prefs?.homeShortcut]);
  // Item 52: Windows 10 IoT ships with Windows animations off; Aster's screens always animate (motion.rs).
  useEffect(() => {
    if (isTauri) void invoke("set_interface_motion").catch(() => {});
  }, []);

  const openNavigation = () => {
    if (!navigationAvailable || navigationOpen || navigationClosing) return;
    navigationOnScreen.current = true;
    sound.navigationOpen();
    setNavigationOpen(true);
  };
  const closeNavigation = () => {
    sound.navigationClose();
    setNavigationClosing(true);
    setNavigationOpen(false);
  };
  const selectSection = (section: typeof view) => {
    if (!navigationAvailable || navigationClosing || selectedSection.current !== null) return;
    selectedSection.current = section;
    closeNavigation();
    if (section === view && viewActive && !dashboard) return;

    closeMusicStage();
    if (dashboard) {
      setDashboard(false);
      void restoreGuide(false).catch(() => {});
    }
    useStore.setState({
      ...(section === "settings" ? {} : { view: section }),
      overlay: null, gameMenu: null, installAsk: null, cancelAsk: null, accountAsk: null, youtubeSiteOpen: false,
      detailsId: null, detailsBackToSearch: false, resumeSearch: false, mediaFromHome: false, mediaFolderId: null,
    });
    if (section === "settings") openAsterSettings();
  };
  const navigationExit = () => {
    navigationOnScreen.current = false;
    setNavigationClosing(false);
    selectedSection.current = null;
    navigationWaiters.current.splice(0).forEach((ready) => ready());
  };
  useEffect(() => {
    if (!navigationAvailable && navigationOnScreen.current) void waitForNavigation();
  }, [navigationAvailable, waitForNavigation]);
  useEffect(() => {
    if (!navigationOpen) return;
    const selector = ".aster-inline-keyboard, .aster-text-prompt";
    const present = new Set(document.querySelectorAll(selector));
    const observer = new MutationObserver(() => {
      if ([...document.querySelectorAll(selector)].some((node) => !present.has(node))) void waitForNavigation();
    });
    observer.observe(document.body, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [navigationOpen, waitForNavigation]);
  // View/Back reaches the shell even when a nested screen has focus. Provisional actions and
  // other shortcuts keep their regular input priorities while the accordion is closed.
  useInput((action, repeat) => {
    if (action !== "view" || navigationOpen) return false;
    // Not over a text keyboard: the navigation took the pad and the keyboard stayed behind on the next screen.
    if (document.querySelector(".aster-inline-keyboard, .aster-text-prompt")) return "silent";
    if (!repeat) openNavigation();
    return "silent";
  }, Layer.update - 2, navigationAvailable && !shellGuide, undefined, undefined, true);

  // Shell-level controls; views pass through anything they don't use.
  useInput((a) => {
    const s = useStore.getState();
    switch (a) {
      case "y":
      case "search":
        useStore.setState({ overlay: "search" });
        return;
      case "b":
        if (s.mediaFromHome) {
          useStore.setState({ view: "home", mediaFromHome: false, mediaFolderId: null });
          return;
        }
        if (shellShortcuts && !shellGuide) openNavigation();
        return "silent";
      default:
        return "silent";
    }
  }, Layer.base);

  useInput((action) => {
    // Y opens the global search only where it has nothing of its own to search: Settings searches its
    // settings, Apps its apps, the media tabs their catalogues; News and Discord have no search.
    const ownSearch = ["streaming", "music", "spotify", "youtubeMusic", "settings", "apps"].includes(view);
    const noSearch = view === "news" || view === "discord";
    if (!noSearch && !ownSearch && (action === "search" || action === "y")) {
      useStore.setState({ overlay: "search" });
      return;
    }
    return false;
  }, Layer.shortcuts, shellShortcuts && !navigationOpen);
  // The screensaver shows its games the way the Home does, whatever tab or page it came up over.
  const bgMode = ambient ? "home" : detailsId ? "page" : view === "home" || view === "apps" || view === "tonight" ? "home" : "dim";
  const panelOpen = dashboardPresent || overlay === "menu";
  const pageSuspended = panelOpen || !!license.request;
  const sceneFrame = dashboard ? asterDashboardFrame : null;
  const sceneTransform = sceneFrame ? `translate(${sceneFrame.left}px, ${sceneFrame.top}px) scale(${
    sceneFrame.width / Math.max(1, window.innerWidth)}, ${sceneFrame.height / Math.max(1, window.innerHeight)})` : undefined;

  return (
    <MotionConfig reducedMotion="user">
    {isTauri && (prefs?.keepAwakeForDownloads ?? prefs?.keepAwakeForSteamDownloads) !== false && <DownloadActivity />}
    {/* After setup's last A neither starts until the Home has composed itself (homeIntro.ts); then they fade in. */}
    <GameTheme blocked={welcomeVisible || youtubeInFront} callHold={discordMusicHold} />
    <InterfaceMusic blocked={cinemaPlayerOpen || welcomeVisible || youtubeInFront || !!launching || updateShown} idle={idle} callHold={discordMusicHold} />
    <div key={lang} ref={mainSurface} inert={welcomeVisible} data-gaming-mode={gamingActive || undefined} className={`app aster-${prefs?.theme ?? "dark"} view-${view} ${prefs?.dimUninstalled === false ? "uninstalled-undimmed" : ""} ${prefs?.gameCoverShape === "square" ? "game-covers-square" : ""} ${detailsId ? "has-page" : ""} ${idle ? "is-idle" : ""} ${ambient ? "is-ambient" : ""} ${setup ? "has-setup" : ""}`}>
      <Boundary><ShellGuideContext.Provider value={shellGuide}><SectionRibbonProvider>
      <SuspendedSurface.Provider value={pageSuspended}>
      <div className="aster-scene" data-dashboard-preview={sceneFrame !== null || undefined} inert={pageSuspended}
        aria-hidden={pageSuspended || undefined} style={{ transform: sceneTransform, opacity: sceneFrame?.visible === false ? 0 : undefined }}>
      <Background mode={bgMode} ambient={ambient} hideArtwork={!ambient && bgMode === "dim" &&
        (view === "library" || view === "emulation" || view === "gamepass" || view === "steam" || view === "xboxstore" || !!custom)} />
      <TopBar weather={weather} navigationAvailable={navigationAvailable && !shellGuide} controlCenterShortcut={controlCenterShortcut}
        navigationOpen={navigationAvailable && navigationOpen} navigationClosing={navigationClosing} selection={selectedSection.current} openNavigation={openNavigation}
        closeNavigation={closeNavigation} selectSection={selectSection} navigationExit={navigationExit} />
      <RetainedTab selected={view === "home"}>
        <HomeTab active={viewActive && view === "home"}
          measureMotion={view === "home" && guidesReady && !shellGuide && !pageSuspended && !ambient && !idle && !gameVeil} />
      </RetainedTab>
      <RetainedTab selected={view === "apps"} warm={warm.has("apps")}>
        <AppsTab active={viewActive && view === "apps"} />
      </RetainedTab>
      <RetainedTab selected={view === "library"} warm={warm.has("library")}>
        <LibraryTab active={viewActive && view === "library"} />
      </RetainedTab>
      <RetainedTab selected={view === "emulation"}>
        <LibraryTab active={viewActive && view === "emulation"} emulation />
      </RetainedTab>
      <RetainedTab selected={view === "steam"} warm={warm.has("steam")}>
        <SteamTab active={viewActive && view === "steam"} />
      </RetainedTab>
      <RetainedTab selected={view === "gamepass"} warm={warm.has("gamepass")}>
        <GamePassTab active={viewActive && view === "gamepass"} />
      </RetainedTab>
      <RetainedTab selected={view === "xboxstore"} warm={warm.has("xboxstore")}>
        <XboxStoreTab active={viewActive && view === "xboxstore"} />
      </RetainedTab>
      <RetainedTab selected={view === "settings"} warm={warm.has("settings")}>
        <SettingsTab active={viewActive && view === "settings"} />
      </RetainedTab>
      {/* Views mounted on demand fade out as they leave, like the retained tabs: never a cut, never two at once. */}
      <OnDemandView selected={view === "news" && (viewActive || dashboard) && !setup}>{() => <main className="news-tab-view"><NewsWidget primary /></main>}</OnDemandView>
      <OnDemandView selected={view === "tonight"}>{(selected) => <TonightTab active={viewActive && selected} />}</OnDemandView>
      {prefs?.tabs?.map((tab) => <OnDemandView key={`custom:${tab.id}`} lazy={false} selected={view === `custom:${tab.id}`}>
        {(selected) => <LibraryTab key={tab.id} active={viewActive && selected} custom={tab} />}
      </OnDemandView>)}
      <OnDemandView keepAlive warm={warm.has("music")} selected={view === "music"} homeLoader="default" loaderActive={viewActive}>
        {(selected, setWaiting) => <LocalMusicTab active={viewActive && selected} selectedFolderId={mediaFolderId} setHomeWaiting={setWaiting} />}
      </OnDemandView>
      <OnDemandView keepAlive warm={warm.has("spotify")} selected={view === "spotify"} homeLoader="spotify" loaderActive={viewActive}>
        {(selected, setWaiting) => <SpotifyTab active={viewActive && selected} setHomeWaiting={setWaiting} />}
      </OnDemandView>
      <OnDemandView keepAlive warm={warm.has("youtubeMusic")} selected={view === "youtubeMusic"} homeLoader="spotify" loaderActive={viewActive}>
        {(selected, setWaiting) => <YouTubeMusicTab active={viewActive && selected} setHomeWaiting={setWaiting} />}
      </OnDemandView>
      <OnDemandView keepAlive warm={warm.has("streaming")} selected={view === "streaming"} homeLoader="default" loaderActive={viewActive}>
        {(selected, setWaiting) => <StreamingTab active={viewActive && selected} setHomeWaiting={setWaiting} />}
      </OnDemandView>
      <OnDemandView keepAlive selected={view === "discord"}>{(selected) => <DiscordTab active={viewActive && selected} />}</OnDemandView>
      <AnimatePresence>{!setup && detailsId && <Page key="details-page" />}</AnimatePresence>
      </div>
      </SuspendedSurface.Provider>
      <Menu target={dashboard && !holdingCenter ? undefined : controlCenterTarget} hidden={dashboard && !holdingCenter && !centerOverDashboard} onPanelExited={panelExited} />
      <AnimatePresence onExitComplete={() => { if (!dashboardOpen.current) setDashboardPresent(false); }}>{dashboard && <WindowDashboard key="window-dashboard" ready={dashboardReady} {...dashboardEntry} covered={centerOverDashboard || uncovering}
        panelClosing={uncovering && !centerOverDashboard && !returningPanel.current}
        returnAfterPanel={returnAfterPanel} onPanelReturnDone={resetPanelReturn}
        onAsterPreview={setAsterDashboardFrame} onYouTubePreview={setYouTubeDashboardFrame}
        dismiss={toAster => {
          if (toAster && useStore.getState().gameVeil) useStore.setState({ gameVeil: false });
          setDashboard(false);
          closePanelOverlay();
        }} />}</AnimatePresence>
      <SuspendedSurface.Provider value={pageSuspended}>
      {!setup && <SearchOverlay />}
      <AnimatePresence>
        {!setup && menuGame && <GameQuickMenu key={menuGame.id} game={menuGame}
          onClose={() => useStore.setState((state) => state.gameMenu?.id === menuGame.id ? { gameMenu: null } : state)} />}
      </AnimatePresence>
      <Suspense fallback={null}><AnimatePresence>{!setup && musicFullscreen && <MusicStageHost key="music-stage" />}</AnimatePresence></Suspense>
      </SuspendedSurface.Provider>
      <LaunchOverlay />
      <SaveConflictSheet />
      {license.request && <SteamLicense key={license.request.ticket} {...license} paused={panelOpen} />}
      {/* E25: the window manager has its own opaque canvas. The sheet (z 57) over it (z 40) hid Aster's card, the
          title and the options, while Windows still drew the previews above everything. */}
      <div className={`game-veil${gameVeil && !launching && !dashboard ? " is-on" : ""}${launching ? " is-cut" : ""}`} aria-hidden="true" />
      <SuspendedSurface.Provider value={pageSuspended}>
      {!setup && <CancelPrompt />}
      {!setup && <StoreAccountPrompt />}
      <Setup paused={overlay === "menu"} />
      <UpdateOffer />
      <NewConsoleOffer />
      <XboxSavesNotice ready={ambientReady && !setup} />
      <SetupPadPermission />
      <SteamQrOffer ready={ambientReady && !setup} />
      <XboxSignInOffer ready={ambientReady && !setup} />
      <PadShortcutsNote ready={ambientReady && !setup} />
      <UpdateScreen />
      {ambient && <AmbientCaption weather={weather} />}
      </SuspendedSurface.Provider>
      <Toasts target={controlCenterTarget} aboveNavigation={navigationOpen || navigationClosing} inControlCenter={overlay === "menu"} onIncomingCall={waitForNavigation} onCallPresence={setIncomingCall}
        canAnswerCall={!navigationOpen && !navigationClosing}
        onRenderedNoticesChange={dashboard && youtubeDashboardFrame ? setRenderedNotices : undefined} />
      {youtubeSiteOpen && <YouTubeSite suspended={youtubeSuspended} preview={youtubePreview} />}
      {navigationGuideVisible && <NavigationFirstVisit />}
      {controlCenterGuideVisible && <ControlCenterFirstVisit />}
      {windowDashboardGuideVisible && <WindowDashboardFirstVisit />}
      {/* Andrea, 10 Dec (E24): no «Control Center» hint over the launch window. */}
      {(!showingLaunch || dashboard) && !(controlCenterTarget && gameVeil && !dashboard && !launching) &&
        youtubeSuspended && !navigationOpen && !navigationClosing && !shellGuide && <HintBar shellShortcuts={shellShortcuts}
        navigationShortcut={navigationAvailable} controlCenterShortcut={controlCenterShortcut} />}
      </SectionRibbonProvider></ShellGuideContext.Provider></Boundary>
    </div>
    {welcomeVisible && <div ref={welcomeSurface} className={`startup-welcome is-${introTheme}`} data-hide-launch-pointer={gamingActive && !startupError || undefined} data-leaving={welcomePhase === "leaving" && !startupError || undefined}>
      {startupError ? <div className="startup-welcome-message" role="alert">
        <p>{t("Startup failed: {error}", { error: startupError })}</p>
        <button type="button" className="btn" autoFocus onClick={() => window.location.reload()}>{t("Retry")}</button>
      </div> : welcomeStart !== null && <div className="startup-welcome-message" role="status">
        <AsterIntro variant={STARTUP_INTRO_VARIANT} label={t("Welcome to Aster")} diving={welcomePhase === "diving"} />
      </div>}
      {!startupError && <div className="home-intro-veil" aria-hidden="true" />}
    </div>}
    <HomeIntro />
    <ModeTransition />
    </MotionConfig>
  );
}
