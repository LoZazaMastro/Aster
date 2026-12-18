import { motion } from "motion/react";
import { useHomeIntro } from "../homeIntro";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, isTauri, toSrc } from "../api";
import { artEdge, demote, hasFailed, isDecoded, isThumbSrc, loadImage, Priority, thumbSrc } from "../artLoader";
import { cachedGameInfo, fetchGameInfo } from "../gameInfo";
import { usePageHidden } from "../hooks";
import { heroCrop, knownHeroCrop } from "../heroArtwork";
import { idleFor } from "../input";
import { gameById, gamesRunning, isGame, useStore } from "../store";
import { streamTrailer } from "../trailer";
import { backgroundTrailer, preferredTrailer } from "../trailerPreference";
import { CinemaBackdropTrailer } from "../views/CinemaExtras";
import { youtubeVideoId } from "../gameMedia";
import type { Game } from "../types";
import { placeholderHue } from "../util";
import { GameHeroMark } from "./GameHero";
import { TrailerSurface } from "./TrailerSurface";

/** How long a game must stay focused before its trailer starts. */
const DWELL = 1700;
/** Matches the fade-out in CSS; the stream is torn down after it. */
const FADE_OUT = 600;
/** Matches the fade-in in CSS: how long a new trailer takes to cover what is under it. */
const FADE_IN = 1400;
/** How long the screensaver keeps the trailer while the next one is on its way up. A YouTube one shows only once it
 *  really plays: the screensaver gives it 22 s before it moves on (App.tsx), so this is a little longer. */
const HELD_LIMIT = 24_000;
/** With nobody around, the trailer gives way to the still art: video costs battery. */
const IDLE_STOP = 3 * 60_000;
// The screensaver's game first: it comes up over any tab or game page (Andrea, 11 Dec).
// Before its first game, over another tab or a page, nothing plays: the game in focus there was not chosen by it.
const trailerGameId = (state: ReturnType<typeof useStore.getState>) => state.showcaseOn
  ? state.showcaseStill ? null : state.showcaseId
  : state.detailsId ?? (state.view === "home" ? state.selectedId : state.focusId);

interface Layer {
  id: string;
  app: boolean;
  revision: number;
  src: string | null;
  /** Hue for a generated backdrop when the game has no art at all. */
  hue: number;
  /** A portrait cover stretched to 16:9 needs extra blur to hide the upscale. */
  soft: boolean;
  cropped?: boolean;
  centered?: boolean;
}

/** Each candidate as the scaled copy (local art), then as the original if the copy can't be had. */
function candidates(paths: string[], edge: number) {
  return paths.flatMap((path) => {
    const scaled = thumbSrc(path, edge);
    return isThumbSrc(scaled) ? [scaled, toSrc(path)] : [scaled];
  });
}

// A local game (the emulated ones) shows its own file at once: its 3840 px copy queued behind the grid's
// hundred covers, and Andrea's emulated game pages stayed a bare gradient meanwhile.
function heroFallback(game: Game, path: string) {
  const scaled = thumbSrc(path, artEdge.hero());
  if (!isThumbSrc(scaled)) return [scaled];
  const original = toSrc(path);
  return game.source === "custom" ? [original, scaled] : [scaled, original];
}
const softSources = (game: Game) => candidates(game.art.cover, artEdge.soft());
const revisionFor = (id: string) => useStore.getState().gameAssociationRevisions[id] ?? 0;

async function first(srcs: string[], priority: Priority): Promise<string | null> {
  for (const src of srcs) if (await loadImage(src, priority)) return src;
  return null;
}

async function layerFor(game: Game, priority = Priority.now): Promise<Layer> {
  const hue = placeholderHue(game.name);
  const identity = { id: game.id, revision: revisionFor(game.id), app: game.kind === "app", hue };
  for (const path of game.art.hero) {
    const crop = await heroCrop(path);
    if (crop) {
      const src = toSrc(crop.path);
      if (await loadImage(src, priority)) return { ...identity, src, soft: false, cropped: true, centered: crop.centered };
    }
    const src = await first(heroFallback(game, path), priority);
    if (src) return { ...identity, src, soft: false };
  }
  return { ...identity, src: await first(softSources(game), priority), soft: true };
}

/** The layer at once when its picture is decoded already (shown before, or preloaded); undefined while unknown. */
function readyLayer(game: Game): Layer | undefined {
  const hue = placeholderHue(game.name);
  const identity = { id: game.id, revision: revisionFor(game.id), app: game.kind === "app", hue };
  for (const path of game.art.hero) {
    const crop = knownHeroCrop(path);
    if (crop === undefined) return undefined;
    const variant = crop ? toSrc(crop.path) : undefined;
    for (const src of [...(variant ? [variant] : []), ...heroFallback(game, path)]) {
      if (isDecoded(src)) return { ...identity, src, soft: false, cropped: src === variant, centered: src === variant && crop?.centered };
      if (!hasFailed(src)) return undefined;
    }
  }
  for (const src of softSources(game)) {
    if (isDecoded(src)) return { ...identity, src, soft: true };
    if (!hasFailed(src)) return undefined;
  }
  return { ...identity, src: null, soft: true };
}

/** Every picture a game's background may come from, for keeping its preloads. */
export const backgroundSources = (game: Game) => [...game.art.hero.flatMap((path) => {
  const crop = knownHeroCrop(path);
  return [...(crop ? [toSrc(crop.path)] : []), ...heroFallback(game, path)];
}), ...softSources(game)];

/**
 * Decodes a game's background ahead of time (the Home asks for the games beside the selected one),
 * so that selecting it shows it at once.
 */
export function preloadBackground(game: Game | undefined, priority = Priority.preload) {
  if (game && !readyLayer(game)) void layerFor(game, priority);
}

/**
 * The focused game's trailer over its art (or the open page's game), muted and looping, once
 * focus has rested on it for a moment. Paused under overlays; stopped while a game runs or
 * Aster is out of sight.
 */
function Trailer({ pageId }: { pageId: string | null }) {
  const focusId = useStore(trailerGameId);
  const revision = useStore((state) => focusId ? state.gameAssociationRevisions[focusId] ?? 0 : 0);
  const now = { key: JSON.stringify([focusId, revision]), focusId, revision };
  // A trailer that was on screen stays mounted while it fades out (never a cut to the art beneath):
  // only the one that was showing, and only for the length of the fade.
  const presented = useRef<string | null>(null);
  const [latest, setLatest] = useState(now);
  const [leaving, setLeaving] = useState<typeof now | null>(null);
  // In the screensaver the still art is never seen between two trailers: the one before stays whole,
  // and playing, until the next one is really on screen and has covered it.
  const showcase = useStore((state) => state.showcaseOn);
  const queuedId = useStore((state) => state.showcaseOn ? state.showcaseNextVideo?.id ?? null : null);
  const queuedRevision = useStore((state) => queuedId ? state.gameAssociationRevisions[queuedId] ?? 0 : 0);
  const [held, setHeld] = useState(false);
  if (latest.key !== now.key) {
    setLatest(now);
    // A trailer still held because the game after it never showed one stays for the next game too.
    const previous = presented.current === latest.key ? latest : leaving && held ? leaving : null;
    setLeaving(previous?.key === now.key ? null : previous);
    // The game coming has only a picture: there is no trailer to wait for, this one leaves in its usual fade.
    setHeld(showcase && !!now.focusId && !useStore.getState().showcaseStill);
  }
  useEffect(() => {
    if (!leaving || held) return;
    const timer = setTimeout(() => setLeaving((current) => current === leaving ? null : current), FADE_OUT + 80);
    return () => clearTimeout(timer);
  }, [leaving, held]);
  // A held trailer waits for the next one to cover it, but not for ever: a game with only a picture, a
  // trailer that fails, or the screensaver ending lets it go in the usual fade.
  useEffect(() => {
    if (!leaving || !held) return;
    if (!showcase) { setHeld(false); return; }
    const timer = setTimeout(() => {
      // The next one is already on its way up: it takes this one away itself once it covers it.
      if (presented.current === now.key && leaving.key !== now.key) return;
      setHeld(false);
      // The name in the corner does not outlive the trailer it belonged to.
      if (useStore.getState().showcaseShownId === leaving.focusId) useStore.setState({ showcaseShownId: null });
    }, HELD_LIMIT);
    return () => clearTimeout(timer);
  }, [leaving, held, showcase]);
  // The name in the corner belongs to the trailer on screen: the one playing as the screensaver begins is the first.
  useEffect(() => {
    if (showcase && presented.current === now.key) useStore.setState({ showcaseShownId: focusId });
  }, [showcase]); // eslint-disable-line react-hooks/exhaustive-deps
  const covering = useRef(0);
  useEffect(() => () => window.clearTimeout(covering.current), []);
  const players = [<TrailerPlayback key={now.key} focusId={focusId} revision={revision}
    onPresented={(on) => {
      const state = useStore.getState();
      const { showcaseOn, showcaseShownId } = state;
      if (on) {
        if (showcaseOn && (state.showcaseStill || state.showcaseId !== focusId)) return;
        presented.current = now.key;
        if (showcaseOn) useStore.setState({ showcaseShownId: focusId, showcaseStoppedId: null, showcaseStoppedAt: null });
        // The one underneath goes once this one is opaque: nothing shows through while they cross.
        window.clearTimeout(covering.current);
        covering.current = window.setTimeout(() => setLeaving((current) => current && current.key !== now.key ? null : current), FADE_IN + 120);
      } else if (presented.current === now.key) {
        // It went before it had covered the one underneath: that one is not taken away under it.
        window.clearTimeout(covering.current);
        const previous = showcaseOn && held ? leaving : null;
        presented.current = previous?.key ?? null;
        if (showcaseShownId === focusId) useStore.setState({ showcaseShownId: previous?.focusId ?? null });
        if (!previous) setHeld(false);
      }
    }} />];
  if (leaving && leaving.key !== now.key && (!pageId || leaving.focusId === pageId)) {
    players.unshift(<TrailerPlayback key={leaving.key} focusId={leaving.focusId} revision={leaving.revision} leaving held={held} />);
  }
  if (queuedId && queuedId !== focusId) {
    const key = JSON.stringify([queuedId, queuedRevision]);
    // The queued player becomes the current one in place. Reinserting an iframe would reload it.
    if (!leaving || leaving.key === now.key) players.push(<TrailerPlayback key={key} focusId={queuedId} revision={queuedRevision} priming />);
  }
  return <>{players}</>;
}

function TrailerPlayback({ focusId, revision, leaving = false, held = false, priming = false, onPresented }: {
  focusId: string | null; revision: number; leaving?: boolean; priming?: boolean;
  /** Leaving, but kept whole and playing until the next trailer has covered it (the screensaver). */
  held?: boolean;
  onPresented?: (on: boolean) => void;
}) {
  const notify = useRef(onPresented);
  notify.current = onPresented;
  const enabled = useStore((s) => s.showcaseOn ? true
    : s.detailsId !== null ? s.settings?.aster?.showDetailsTrailer !== false : s.settings?.trailers ?? false);
  const preference = useStore((s) => focusId ? s.settings?.aster?.preferredGameTrailers?.[focusId] : undefined);
  // Automatic trailers belong to the games Home and an explicitly opened game.
  const onStage = useStore((s) => s.view === "home" || s.detailsId !== null || s.showcaseOn);
  const showcase = useStore((s) => s.showcaseOn);
  // Options on this game's details leave the same backdrop playing behind the blur.
  const covered = useStore((s) => s.overlay !== null || (s.gameMenu !== null && s.gameMenu.id !== s.detailsId)
    || s.youtubeSiteOpen || s.launching !== null || s.watching || s.setupStep !== null);
  const running = useStore((s) => gamesRunning(s).length > 0);
  const hidden = usePageHidden();
  const video = useRef<HTMLVideoElement>(null);
  const coveredRef = useRef(covered);
  coveredRef.current = covered;
  const primingRef = useRef(priming);
  primingRef.current = priming;
  const [shown, setShown] = useState(false);
  // Andrea (E17): a game whose trailers are all on YouTube (LaunchBox's, for emulated games) plays one
  // behind the page through the embedded player Cinema uses, muted and seen only once it really plays.
  const [youtube, setYoutube] = useState<string>();
  // The Home composing itself after setup shows the game's art first: the trailer waits for it to end.
  const intro = useHomeIntro((s) => s.playing);
  const live = enabled && onStage && !running && !hidden && !intro && (!leaving || held);

  useEffect(() => {
    const game = gameById(focusId);
    const el = video.current;
    if (!live || !game || !isGame(game) || !el) return;
    const stream = new AbortController();
    let retired = false;
    let broken = false;
    let presented = false;
    let frame: number | undefined;
    let lastTime = 0;
    let lastFrames = 0;
    let lastMotion = performance.now();
    const warm = () => {
      if (!primingRef.current || retired || !el.src) return;
      const end = el.buffered.length ? el.buffered.end(el.buffered.length - 1) : 0;
      const remaining = Number.isFinite(el.duration) && el.duration > 0 ? el.duration - el.currentTime : 5;
      const ready = el.readyState >= HTMLMediaElement.HAVE_FUTURE_DATA && end - el.currentTime >= Math.min(5, remaining - .1);
      reportWarm(ready ? "ready" : "loading");
    };
    const current = () => {
      const state = useStore.getState();
      return !retired && revisionFor(game.id) === revision &&
        (trailerGameId(state) === game.id || state.showcaseOn && state.showcaseNextVideo?.id === game.id);
    };
    const reveal = () => {
      frame = undefined;
      if (!current() || primingRef.current || presented) return;
      presented = true;
      lastTime = el.currentTime;
      lastMotion = performance.now();
      notify.current?.(true);
      setShown(true);
    };
    const playing = () => {
      if (primingRef.current || presented || frame !== undefined) return;
      if (typeof el.requestVideoFrameCallback === "function") frame = el.requestVideoFrameCallback(reveal);
      else reveal();
    };
    const retire = () => {
      if (retired) return;
      retired = true;
      el.removeEventListener("playing", playing);
      el.removeEventListener("canplay", warm);
      if (frame !== undefined) el.cancelVideoFrameCallback(frame);
      notify.current?.(false);
      setShown(false);
      // Only a trailer that was on screen needs its source while the opacity fades.
      if (presented) setTimeout(() => stream.abort(), FADE_OUT);
      else stream.abort();
    };
    const start = setTimeout(async () => {
      try {
        const cached = useStore.getState().showcaseOn ? cachedGameInfo(game.id) : undefined;
        const embed = (info: typeof cached) => youtubeVideoId(preferredTrailer(info, preference) ?? info?.videos?.[0]?.url ?? "");
        const info = (backgroundTrailer(cached, preference) || embed(cached))
          ? cached : await fetchGameInfo(game.id);
        const manifest = backgroundTrailer(info, preference);
        if (!manifest) {
          const embedded = embed(info);
          if (embedded && current()) setYoutube(embedded);
          return;
        }
        if (!current()) return;
        // About two thirds of the screen's pixels is plenty under the shade, and spares the decoder.
        const height = Math.round(innerHeight * devicePixelRatio * 0.6);
        el.addEventListener("playing", playing);
        el.addEventListener("canplay", warm);
        await streamTrailer(el, manifest, height, () => coveredRef.current || primingRef.current, stream.signal);
      } catch (e) {
        if (!current()) return;
        broken = true;
        api.log("warn", `trailer for ${game.name}: playback failed (${e instanceof Error ? e.name : "unknown error"})`);
        if (primingRef.current) reportWarm("failed");
        else if (useStore.getState().showcaseOn) {
          useStore.setState({ showcaseStoppedId: game.id, showcaseStoppedAt: performance.now() });
          // Leave the last picture in place while the scheduler promotes a ready replacement.
          if (presented) return;
        }
        retire();
      }
    // The screensaver chose this game for its trailer: nothing to wait for.
    }, useStore.getState().showcaseOn ? 0 : DWELL);
    const idle = setInterval(() => {
      // The screensaver is made of trailers: there they play for as long as it is up.
      if (useStore.getState().showcaseOn || idleFor() < IDLE_STOP) return;
      clearInterval(idle);
      retire();
    }, 5000);
    const watchdog = setInterval(() => {
      const state = useStore.getState();
      if (primingRef.current) { warm(); return; }
      const quality = el.getVideoPlaybackQuality?.();
      const frames = quality ? quality.totalVideoFrames - quality.droppedVideoFrames : 0;
      const moving = frames > 0 && lastFrames > 0 ? frames > lastFrames : Math.abs(el.currentTime - lastTime) > .035;
      lastFrames = frames;
      lastTime = el.currentTime;
      if (!state.showcaseOn || trailerGameId(state) !== game.id || state.showcaseShownId !== game.id || !presented ||
          retired || document.hidden || coveredRef.current) {
        lastMotion = performance.now();
        return;
      }
      if (moving) {
        lastMotion = performance.now();
        if (state.showcaseStoppedId === game.id) {
          if (!el.error && !broken) useStore.setState({ showcaseStoppedId: null, showcaseStoppedAt: null });
          else useStore.setState({ showcaseStoppedAt: lastMotion });
        }
        return;
      }
      if (performance.now() - lastMotion < 4500 || state.showcaseStoppedId === game.id) return;
      if (isTauri) {
        const end = el.buffered.length ? el.buffered.end(el.buffered.length - 1) : el.currentTime;
        void api.log("warn", `screensaver: ${game.name} stopped advancing, ready ${el.readyState}, network ${el.networkState}, paused ${el.paused}, buffer ${Math.max(0, end - el.currentTime).toFixed(1)} s`);
      }
      useStore.setState({ showcaseStoppedId: game.id, showcaseStoppedAt: lastMotion });
    }, 750);
    return () => {
      clearTimeout(start);
      clearInterval(idle);
      clearInterval(watchdog);
      if (primingRef.current) reportWarm("loading");
      setYoutube(undefined);
      retire();
    };
  }, [focusId, live, preference, revision]);

  useEffect(() => {
    const el = video.current;
    if (!el?.src) return;
    // A trailer on its way out keeps moving while it fades.
    if (leaving) return;
    if (covered || !live || priming) el.pause();
    else el.play().catch(() => {});
  }, [covered, live, leaving, priming]);

  const reportWarm = (status: "loading" | "ready" | "failed") => {
    const next = useStore.getState().showcaseNextVideo;
    if (next?.id === focusId && next.status !== status && next.status !== "failed") {
      useStore.setState({ showcaseNextVideo: { id: next.id, status } });
    }
  };

  return <>
    <TrailerSurface
      videoRef={video}
      backdrop
      shown={shown && live && !priming}
      className={"bg-trailer" + (shown && live && !priming ? " is-shown" : "")}
      preload="auto"
      muted
      playsInline
      disablePictureInPicture
    />
    {/* Held in the screensaver it keeps playing until the next one covers it; on screen it counts as presented. */}
    {youtube && <CinemaBackdropTrailer id={youtube} active={live && !covered} dwell={showcase ? 0 : undefined} priming={priming} showcase={showcase}
      onReady={priming ? (ready) => reportWarm(ready ? "ready" : "loading") : undefined}
      onUnavailable={priming ? () => reportWarm("failed") : undefined}
      onShown={(on) => { if (!leaving) notify.current?.(on); }} />}
  </>;
}

/**
 * Full-bleed art of the focused game. New art arrives like a focus pull: it starts
 * slightly oversized and soft, then settles sharp while the old frame dissolves.
 */
export function Background({ mode, ambient = false, hideArtwork = false }: {
  mode: "home" | "dim" | "page"; ambient?: boolean; hideArtwork?: boolean;
}) {
  // On the Home the art follows the selection itself: the short settling wait of the focus (store.ts)
  // is for the trailer and the accent, and a background decoded already can show at once.
  // The library's focus never picks the art: a game passed over there shows its background only
  // once its page is opened. The Apps show the selected app's own art, nothing left from elsewhere.
  const appScene = useStore((s) => s.view === "apps" && !ambient && mode !== "page");
  const trailerScene = useStore((s) => ambient && !s.showcaseStill);
  const id = useStore((s) => {
    if (hideArtwork || trailerScene) return null;
    if (s.showcaseOn && s.showcaseId) return s.showcaseId;
    if (s.detailsId) return s.detailsId;
    if (s.view === "apps") return s.selectedId && s.games.find((item) => item.id === s.selectedId)?.kind === "app" ? s.selectedId : null;
    return s.view === "home" ? s.showcaseId ?? s.selectedId ?? s.focusId : s.selectedId;
  });
  const game = useStore((s) => id ? s.games.find((item) => item.id === id) ?? s.catalog.find((item) => item.id === id) ?? s.storeGames[id] : undefined);
  const art = game?.art;
  const revisions = useStore((state) => state.gameAssociationRevisions);
  const revision = id ? revisions[id] ?? 0 : 0;
  const composition = useStore((s) => id ? s.settings?.aster?.heroComposition?.[id] : undefined);
  // Wide unless the game itself chose otherwise: the general setting left Settings (Andrea, 9 Dec).
  const layout = useStore((s) => (id && s.settings?.aster?.heroByGame?.[id]) || "fit");
  const [layer, setLayer] = useState<Layer | null>(null);
  const want = useRef<string | null>(null);

  // Layout effect: a background decoded already replaces the old one before the next paint.
  useLayoutEffect(() => {
    // Behind the library the art is hidden, not dropped: back on the Home it is there at once.
    if (hideArtwork) return;
    // Selected past before its picture started loading: it goes back behind the others (the Home
    // drops it from the queue unless it is beside the new selection).
    const passed = gameById(want.current);
    if (passed && passed.id !== id) demote(backgroundSources(passed));
    want.current = id;
    const game = gameById(id);
    if (!game) {
      setLayer(null);
      return;
    }
    const ready = readyLayer(game);
    if (ready) return setLayer((current) => current?.id === ready.id && current.revision === ready.revision && current.src === ready.src ? current : ready);
    // The latest selection wins: an older one that finishes later is dropped.
    let active = true;
    void layerFor(game).then((next) => { if (active && next.revision === revisionFor(game.id)) setLayer(next); });
    return () => { active = false; };
  }, [id, art, hideArtwork, revision]);

  // Behind the library the layers stay mounted and hidden (aster.css), as they were last shown: back
  // on the Home the same picture is there at once, without fading in from nothing again.
  const shownMode = useRef(mode);
  if (!hideArtwork) shownMode.current = mode;
  const layersMode = shownMode.current;
  const pageId = mode === "page" ? id : null;

  const visibleLayer = layer && layer.revision === (revisions[layer.id] ?? 0) ? layer : null;
  const mark = !hideArtwork && !trailerScene && visibleLayer?.id === id && mode !== "dim" && game && composition
    ? <GameHeroMark composition={composition} art={game.art} title={game.name} />
    : null;

  return (
    <div className={hideArtwork ? "bg library-background" : `bg bg-${mode} hero-${layout}`}>
      {!trailerScene && <Layers layer={visibleLayer} revisions={revisions} mode={layersMode} pageId={pageId} appScene={appScene} layout={layout} mark={mark} markId={id} />}
      {!hideArtwork && <>
        {!appScene && <Trailer pageId={pageId} />}
        <div className="bg-light" />
        <div className="bg-shade" />
        <div className="bg-grain" />
      </>}
    </div>
  );
}

type Shown = { key: string; layer: Layer; leaving: boolean };
/** Least time (ms) a background is the newest before another replaces it. */
const PACE = 240;
let shownSerial = 0;

/**
 * The backgrounds on screen, newest on top. A new one dissolves in over the ones beneath, which
 * keep coming up as they were and are let go only once a newer one covers them completely: what
 * shows through can only ever be a more recent game, never one from further back, however fast
 * the shelf is run along, and there is never a frame with no background at all.
 */
function Layers({ layer, revisions, mode, pageId, appScene, layout, mark, markId }: {
  layer: Layer | null; revisions: Record<string, number>; mode: "home" | "dim" | "page";
  pageId: string | null; appScene: boolean; layout: string; mark: React.ReactNode; markId: string | null;
}) {
  const [stack, setStack] = useState<Shown[]>([]);
  const latest = useRef(layer);
  latest.current = layer;
  // A "fit" hero doesn't fill the screen: a newer one never covers the older ones completely, so
  // they would keep showing around it. There the older backgrounds fade out as the new one comes in.
  const partial = useRef(false);
  partial.current = !!layer?.cropped || (layout === "fit" && mode !== "dim");
  const pushedAt = useRef(-Infinity);
  const timer = useRef<number | undefined>(undefined);
  useLayoutEffect(() => {
    const push = () => {
      const current = latest.current;
      const next = pageId && current?.id !== pageId ? null : current;
      pushedAt.current = performance.now();
      setStack((previous) => {
        const layers = pageId && previous.some(({layer}) => layer.id !== pageId)
          ? previous.filter(({layer}) => layer.id === pageId) : previous;
        const top = layers.at(-1);
        if (next && top && !top.leaving && top.layer === next) return layers;
        if (pageId && !next) return layers;
        // No game: everything fades out together, so no layer surfaces from under another.
        if (!next) return layers.map((shown) => shown.leaving ? shown : { ...shown, leaving: true });
        const below = partial.current ? layers.map((shown) => shown.leaving ? shown : { ...shown, leaving: true }) : layers;
        return [...below, { key: `${next.id}:${++shownSerial}`, layer: next, leaving: false }];
      });
    };
    // A new background has a moment to come up before the next replaces it; meanwhile only the
    // latest selection is kept, so a run along the shelf doesn't stack a layer per step.
    window.clearTimeout(timer.current);
    const wait = pageId ? 0 : PACE - (performance.now() - pushedAt.current);
    if (wait <= 0) push();
    else timer.current = window.setTimeout(push, wait);
  }, [layer, pageId]);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  useEffect(() => {
    if (stack.length < 2 && !stack.some((shown) => shown.leaving)) return;
    // In case an entrance or an exit never reports its end (an interrupted or skipped animation):
    // well after the newest has fully come up, only it is kept.
    const sweep = setTimeout(() => setStack((previous) => previous.filter((shown, index) => !shown.leaving && index === previous.length - 1)), 1600);
    return () => clearTimeout(sweep);
  }, [stack]);
  // Covered completely by a newer background: nothing beneath it can show any more.
  const covered = (key: string) => setStack((previous) => {
    const index = previous.findIndex((shown) => shown.key === key);
    return index > 0 && !previous[index].leaving ? previous.slice(index) : previous;
  });
  // News and other views can leave a game fading beneath the next scene. Apps only show app art.
  const visible = stack.filter(({ layer }) => (!appScene || layer.app)
    && (!pageId || layer.id === pageId) && layer.revision === (revisions[layer.id] ?? 0));

  return <>
    {visible.map(({ key, layer, leaving }, index) => {
      const newest = index === visible.length - 1 && !leaving;
      const plain = mode === "dim" || layout === "fit" || layer.cropped;
      return (
        <motion.div
          key={key}
          className={`bg-layer ${layer.soft ? "soft" : ""}`}
          initial={plain ? { opacity: 0 } : { opacity: 0, scale: 1.09, filter: "blur(14px)" }}
          animate={leaving
            ? { opacity: 0, transition: { duration: 0.9, ease: "easeOut" } }
            : plain ? { opacity: 1 } : { opacity: 1, scale: 1, filter: "blur(0px)" }}
          transition={{ duration: pageId ? 0.35 : 1.1, ease: [0.16, 1, 0.3, 1] }}
          onAnimationComplete={() => {
            if (leaving) setStack((previous) => previous.filter((shown) => shown.key !== key));
            else covered(key);
          }}
        >
          {(layer.cropped || (layout === "fit" && mode !== "dim")) && !layer.soft && layer.src ? (
            <div className="aster-fit-hero" data-hero-crop={layer.cropped || undefined}>
              <img className="aster-hero-image" style={layer.centered ? { aspectRatio: "16 / 9" } : undefined} src={layer.src} alt="" draggable={false} />
              {newest && layer.id === markId && mark}
            </div>
          ) : <><div className="bg-image"
            style={{
              backgroundImage: layer.src
                ? `url("${layer.src}")`
                : `radial-gradient(60% 70% at 72% 28%, hsl(${(layer.hue + 42) % 360} 70% 45% / 0.75), transparent 70%), linear-gradient(160deg, hsl(${layer.hue} 50% 22%), hsl(${(layer.hue + 42) % 360} 60% 7%))`,
            }}
          />{newest && layer.id === markId && mark}</>}
        </motion.div>
      );
    })}
  </>;
}
