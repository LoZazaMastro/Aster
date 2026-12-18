import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { create } from "zustand";
import { isTauri } from "../api";
import { forgetStream, gameAudioGain, gameThemeEffects, resolveGameAudioSrc, youtubeVideoId, type GameTrack } from "../gameMedia";
import { claimGameThemePreview, useGameThemePreviewActive } from "../gameThemePreviewAudio";
import { usePageHidden } from "../hooks";
import { useMusic } from "../music";
import { useHomeIntro } from "../homeIntro";
import { gamesRunning, useStore } from "../store";
import { prepareThemeAnalysis, useLocalThemeMixer } from "../themeMix";
import { useUserMusicBlocks } from "../userMusicPlayback";

const useThemeScene = create<{ homeId: string | null; coveredDetailsId: string | null; unavailable?: { id: string; src: string } }>()(() => ({
  homeId: null, coveredDetailsId: null,
}));

export function useThemeUnavailable(id: string | null, src?: string) {
  return useThemeScene(state => !!id && state.unavailable?.id === id && state.unavailable.src === src);
}

export function useHomeGameTheme(id: string | null) {
  useLayoutEffect(() => { useThemeScene.setState({ homeId: id }); }, [id]);
}

export function useDetailsThemeCover(id: string | null, covered: boolean) {
  useLayoutEffect(() => { useThemeScene.setState({ coveredDetailsId: covered ? id : null }); }, [id, covered]);
}

function seekStart(audio: HTMLAudioElement, start: number) {
  audio.currentTime = start > 0 && start < audio.duration ? start : 0;
}

type AudioProps = { track: GameTrack; active: boolean; onFailure?: () => void; onPlaying?: () => void; preview?: boolean;
  onEnded?: () => void; audioRef?: RefObject<HTMLAudioElement | null>; gain?: number; bundledSource?: string;
  /** Comes in over this many ms when it starts (the first music after the Home composes itself). */
  fadeIn?: number;
  /** The Home and details player: every start and resume fades in, every stop fades out (never a cut). */
  fades?: boolean; callHold?: boolean;
  /** Runs once it is silent while inactive (faded out and paused, or never started). */
  onSilent?: () => void };

/** How long a theme takes to come in, and to go when the selection moves on or something covers it. */
export const THEME_FADE_IN_MS = 700;
export const THEME_FADE_OUT_MS = 450;

export function GameThemeAudio(props: AudioProps) {
  const { src, folder, kind, downloaded } = props.track;
  const local = isTauri && (!!folder || kind === "local" || downloaded === true);
  return <GameThemeAudioElement key={JSON.stringify([src, folder, kind, downloaded, local])} {...props} local={local} />;
}

function GameThemeAudioElement({ track, active, local, onFailure, onPlaying, preview, onEnded, audioRef, gain, bundledSource, fadeIn = 0, fades = false, callHold = false, onSilent }: AudioProps & { local: boolean }) {
  const ownAudio = useRef<HTMLAudioElement>(null);
  const audio = audioRef ?? ownAudio;
  const finished = useRef(false);
  const failure = useRef(onFailure);
  failure.current = onFailure;
  const silent = useRef(onSilent);
  silent.current = onSilent;
  const [src, setSrc] = useState<string | null>(null);
  // A stream link that stopped working (YouTube links expire) is resolved again, resuming where it was;
  // a fresh link that fails again within a minute is a real failure.
  const [attempt, setAttempt] = useState(0);
  const retriedAt = useRef(-Infinity);
  const resumeAt = useRef(0);
  const { src: path, folder, kind, downloaded, start = 0, loop = false, normalize, surround } = track;
  const masterVolume = useStore((state) => state.settings?.aster?.gameThemeVolume);
  const masterNormalize = useStore((state) => state.settings?.aster?.gameThemeNormalize);
  const masterSurround = useStore((state) => state.settings?.aster?.gameThemeAppMix);
  const volume = gain ?? gameAudioGain(track.volume ?? 50, masterVolume);
  const effects = gameThemeEffects({ gameThemeNormalize: masterNormalize, gameThemeAppMix: masterSurround }, { normalize, surround });
  useLocalThemeMixer(audio, { local, source: src, ...effects });
  // A local theme with level or surround processing is read before it starts (bounded), so the mixer takes
  // it over while it fades in rather than a moment into playback.
  const mixed = fades && local && (effects.normalize || effects.surround);
  const [prepared, setPrepared] = useState<string | null>(null);
  useEffect(() => {
    if (!mixed || !src) return;
    let live = true;
    const done = () => { if (live) setPrepared(src); };
    const timer = window.setTimeout(done, 1200);
    void prepareThemeAnalysis(src).catch(() => {}).finally(done);
    return () => { live = false; window.clearTimeout(timer); };
  }, [mixed, src]);
  const ready = !!src && (!mixed || prepared === src);
  useLayoutEffect(() => {
    if (!preview) return;
    const element = audio.current;
    return () => element?.pause();
  }, [audio, preview]);

  useEffect(() => {
    const element = audio.current;
    let mounted = true;
    const abort = new AbortController();
    if (attempt > 0 && kind === "youtube") {
      const video = youtubeVideoId(path);
      if (video) forgetStream(video);
    }
    const resolve = bundledSource ? Promise.resolve(bundledSource) : resolveGameAudioSrc(path, folder, kind === "local" || downloaded === true, fades ? abort.signal : undefined);
    void resolve.then((resolved) => {
      if (!mounted) return;
      if (resolved) setSrc(resolved);
      else failure.current?.();
    }).catch(() => { if (mounted) failure.current?.(); });
    return () => {
      mounted = false;
      abort.abort();
      element?.pause();
      element?.removeAttribute("src");
      element?.load();
    };
  }, [path, folder, kind, downloaded, bundledSource, fades, attempt]);

  const level = useRef({ volume, fadeIn });
  level.current = { volume, fadeIn };
  // One fade at a time: a new one takes over from the volume the previous one reached. Timers, not
  // animation frames: a hidden window gets no frames, but a page playing audio keeps its timers.
  const fading = useRef<{ timer: number; to: "in" | "out" } | null>(null);
  const stopFade = () => {
    const fade = fading.current;
    if (!fade) return;
    window.clearTimeout(fade.timer);
    fading.current = null;
  };
  const fadeTo = (element: HTMLAudioElement, to: "in" | "out", ms: number, done?: () => void) => {
    stopFade();
    const target = () => to === "in" ? level.current.volume : 0;
    const from = element.volume;
    const finish = () => {
      stopFade();
      element.volume = Math.max(0, Math.min(1, target()));
      done?.();
    };
    if (ms <= 0 || Math.abs(from - target()) < .002) { finish(); return; }
    const begin = performance.now();
    const fade = { timer: 0, to };
    const step = () => {
      if (fading.current !== fade) return;
      const k = Math.min(1, (performance.now() - begin) / ms);
      if (k >= 1) { finish(); return; }
      // Equal-power curves (sine in, cosine out): a crossfade keeps its loudness through the middle.
      const curve = to === "in" ? Math.sin(k * Math.PI / 2) : 1 - Math.cos(k * Math.PI / 2);
      element.volume = Math.max(0, Math.min(1, from + (target() - from) * curve));
      fade.timer = window.setTimeout(step, 16);
    };
    fading.current = fade;
    fade.timer = window.setTimeout(step, 16);
  };
  useEffect(() => stopFade, []);

  useEffect(() => {
    const element = audio.current;
    if (!element || fading.current) return;
    if (!fades || !element.paused) element.volume = volume;
  }, [volume, fades]);

  useEffect(() => {
    const element = audio.current;
    if (preview && element && element.readyState >= 1) seekStart(element, start);
  }, [audio, preview, start]);

  const play = active && volume > 0 && !callHold;
  const beforeCall = useRef<boolean | undefined>(undefined);
  // A theme already paused when it is let go (covered, then its game started) is silent at once.
  const leaving = !!onSilent;
  useEffect(() => {
    const element = audio.current;
    if (!element) return;
    if (callHold) {
      beforeCall.current ??= !element.paused && !element.ended;
      stopFade();
      element.volume = 0;
      if (!element.paused) element.pause();
      silent.current?.();
      return;
    }
    const alreadyQuiet = beforeCall.current === false;
    beforeCall.current = undefined;
    if (alreadyQuiet && play) return;
    if (!play) {
      if (!fades) {
        element.pause();
        return;
      }
      if (element.paused) {
        stopFade();
        silent.current?.();
        return;
      }
      fadeTo(element, "out", THEME_FADE_OUT_MS, () => {
        element.pause();
        silent.current?.();
      });
      return;
    }
    if (!ready || finished.current) return;
    const retry = () => { if (!fades) element.volume = level.current.volume; void element.play().catch(() => {}); };
    let current = true;
    let frame = 0;
    let again = 0;
    const fade = fades ? Math.max(level.current.fadeIn, THEME_FADE_IN_MS) : level.current.fadeIn;
    if (fade > 0 && element.paused) element.volume = 0;
    const begin = () => element.play().then(() => {
      if (!current) return;
      if (fades) { fadeTo(element, "in", fade); return; }
      if (fade <= 0) return;
      const start = performance.now();
      const from = element.volume;
      const step = (now: number) => {
        if (!current) return;
        const k = Math.min(1, (now - start) / fade);
        element.volume = Math.max(0, Math.min(1, from + (level.current.volume - from) * k));
        if (k < 1) frame = requestAnimationFrame(step);
      };
      frame = requestAnimationFrame(step);
    }, (reason) => {
      if (!current) return;
      // pause() or a new source interrupted this start: not a broken file. Try again while it is still wanted.
      if (fades && reason?.name === "AbortError") {
        window.clearTimeout(again);
        again = window.setTimeout(() => { if (current && element.paused && element.getAttribute("src")) void begin(); }, 120);
        return;
      }
      if (reason?.name !== "NotAllowedError") {
        failure.current?.();
        return;
      }
      window.addEventListener("pointerdown", retry, { once: true });
      window.addEventListener("keydown", retry, { once: true });
    });
    if (fades && !element.paused) fadeTo(element, "in", fade);
    else void begin();
    return () => {
      current = false;
      cancelAnimationFrame(frame);
      window.clearTimeout(again);
      if (!fades && audio.current) audio.current.volume = level.current.volume;
      window.removeEventListener("pointerdown", retry);
      window.removeEventListener("keydown", retry);
    };
  }, [play, ready, leaving, callHold]);

  return <audio ref={audio} data-game-theme={path} data-game-theme-preview={preview || undefined} aria-hidden="true" preload="metadata"
    crossOrigin={local ? "anonymous" : undefined} src={src ?? undefined}
    onPlaying={onPlaying} onError={(event) => {
      const video = kind === "youtube" && youtubeVideoId(path);
      if (video) forgetStream(video);
      if (video && fades && performance.now() - retriedAt.current > 60_000) {
        retriedAt.current = performance.now();
        resumeAt.current = event.currentTarget.currentTime;
        setSrc(null);
        setAttempt((count) => count + 1);
        return;
      }
      failure.current?.();
    }}
    onLoadedMetadata={(event) => {
      const element = event.currentTarget;
      const at = resumeAt.current;
      resumeAt.current = 0;
      if (at > 0 && at < element.duration) element.currentTime = at;
      else if (start > 0) seekStart(element, start);
    }}
    onEnded={(event) => {
      if (!loop) {
        finished.current = true;
        onEnded?.();
        return;
      }
      const element = event.currentTarget;
      seekStart(element, start);
      if (play) void element.play().catch(() => {});
    }} />;
}

export function GameThemePreview({ track, active, onStop, onFailure, gain, bundledSource }: {
  track: GameTrack; active: boolean; onStop: () => void; onFailure: () => void; gain?: number; bundledSource?: string;
}) {
  const masterVolume = useStore((state) => state.settings?.aster?.gameThemeVolume);
  const audio = useRef<HTMLAudioElement>(null);
  const [prepared, setPrepared] = useState<string>();
  const audible = active && (gain ?? gameAudioGain(track.volume ?? 50, masterVolume)) > 0;
  const key = JSON.stringify([track.src, track.folder]);

  useLayoutEffect(() => {
    setPrepared(undefined);
    if (!audible) return;
    let live = true;
    const focus = claimGameThemePreview(() => { audio.current?.pause(); onStop(); });
    void focus.ready.then((ready) => {
      if (!live || !focus.isCurrent()) return;
      if (ready) setPrepared(key);
      else onFailure();
    }, () => { if (live && focus.isCurrent()) onFailure(); });
    return () => {
      live = false;
      audio.current?.pause();
      focus.release();
    };
  }, [audible, key, onFailure, onStop]);

  useEffect(() => { if (!active) onStop(); }, [active, onStop]);
  return audible && prepared === key && <GameThemeAudio track={{ ...track, loop: false }} active preview gain={gain} bundledSource={bundledSource} audioRef={audio} onEnded={onStop} onFailure={onFailure} />;
}

/** How long a game must stay selected in the Home before its theme starts: passing over games starts nothing. */
export const HOME_THEME_DWELL_MS = 600;

/** The Home selection once it has stayed put; null while it is still moving. */
function useSettledSelection(value: string | null, ms: number) {
  const [settled, setSettled] = useState<string | null>(null);
  useEffect(() => {
    if (value === null) return;
    const timer = window.setTimeout(() => setSettled(value), ms);
    return () => window.clearTimeout(timer);
  }, [value, ms]);
  return value !== null && settled === value ? value : null;
}

type ThemeLayer = { key: string; id: string; track: GameTrack };
const layerKey = (id: string, track: GameTrack) => JSON.stringify([id, track.src, track.folder ?? "", track.kind ?? ""]);

export function GameTheme({ blocked: shellBlocked = false, callHold = false }: { blocked?: boolean; callHold?: boolean }) {
  // After setup's last A no theme starts until the Home has composed itself; the first one then fades in.
  const intro = useHomeIntro((state) => state.playing);
  const fadeIn = useHomeIntro((state) => state.musicFade);
  const blocked = shellBlocked || intro;
  const homeId = useThemeScene((state) => state.homeId);
  const detailCovered = useThemeScene((state) => state.coveredDetailsId);
  const hidden = usePageHidden();
  const mediaPlaying = useMusic((state) => state.playing || state.fullscreen);
  const previewActive = useGameThemePreviewActive();
  // In the Home the theme plays only while the setting allows it (on by default); details pages always may.
  const homeAllowed = useStore((state) => state.settings?.aster?.gameThemeInHome !== false);
  const detailsId = useStore((state) => state.detailsId);
  const homeCandidate = useStore((state) => state.view === "home" && homeAllowed ? homeId : null);
  // The Home's theme waits until the selection settles; the one playing fades out as soon as it moves.
  const settledHome = useSettledSelection(homeCandidate, HOME_THEME_DWELL_MS);
  // A launcher can outlive its curtain. Keep the same hold as InterfaceMusic
  // until the launch fails, is cancelled, or the game session ends.
  const gameRunning = useStore((state) => gamesRunning(state).length > 0);
  const id = gameRunning ? null : detailsId ?? settledHome;
  const candidate = gameRunning ? null : detailsId ?? homeCandidate;
  const gameMedia = useStore((state) => state.settings?.aster?.gameMedia);
  const themeOf = (game: string | null) => {
    const theme = game ? gameMedia?.[game]?.theme : undefined;
    return theme && theme.enabled !== false ? theme : undefined;
  };
  const track = themeOf(id);
  const covered = useStore((state) => !!(
    state.overlay || state.launching || state.watching || state.cancelAsk || state.renaming ||
    state.setupStep !== null || state.updating || state.updateOffer ||
    (state.detailsId && state.detailsId === detailCovered)
  ));
  // Spotify, YouTube Music or the local player has the floor: the theme waits (or pauses) until it stops.
  // The reading starts with the selection, so it is ready by the time the selection settles.
  const userMusic = useUserMusicBlocks(!!themeOf(candidate) && !blocked && !covered && !hidden);
  const active = !blocked && !covered && !hidden && !mediaPlaying && !userMusic && !previewActive;

  // The theme playing keeps its element while it fades out; one selected again before it is gone comes back from where it was.
  const current: ThemeLayer | null = id && track ? { key: layerKey(id, track), id, track } : null;
  const [scene, setScene] = useState<{ current: ThemeLayer | null; retired: ThemeLayer[] }>({ current: null, retired: [] });
  if ((scene.current?.key ?? null) !== (current?.key ?? null)) {
    const before = scene.current;
    const retired = scene.retired.filter((layer) => layer.key !== current?.key);
    if (before && !retired.some((layer) => layer.key === before.key)) retired.push(before);
    setScene({ current, retired });
  }
  const layers = [...scene.retired.filter((layer) => layer.key !== current?.key), ...(current ? [current] : [])];
  if (!layers.length) return null;
  return <>{layers.map((layer) => {
    const live = layer.key === current?.key;
    const { id: game, track: theme } = layer;
    return <GameThemeAudio key={layer.key} track={theme} fades fadeIn={live ? fadeIn : 0} active={live && active} callHold={callHold}
      onSilent={live ? undefined : () => setScene((state) => ({ ...state, retired: state.retired.filter((item) => item.key !== layer.key) }))}
      onFailure={theme.kind === "youtube" ? () => { useThemeScene.setState({unavailable: {id: game, src: theme.src}}); } : undefined}
      onPlaying={() => {
        if (useThemeScene.getState().unavailable?.id === game) useThemeScene.setState({unavailable: undefined});
      }} />;
  })}</>;
}
