import { useEffect, useRef } from "react";
import { api, toSrc } from "./api";
import { patchAster } from "./aster";
import { musicFile, musicLibrary, removeGameSoundbiteDownloads, removeGameThemeDownloads, resolveYouTubeAudio } from "./asterApi";
import { downloadedThemeSources } from "./gameMediaSelection";
import { errorText } from "./i18n";
import { persistGameThemeRemoval, toast, useStore } from "./store";
import type { AsterSettings } from "./types";

export type GameTrack = { src: string; title: string; kind?: "youtube" | "local"; downloaded?: boolean; folder?: string; volume?: number; start?: number; loop?: boolean; enabled?: boolean; normalize?: boolean; surround?: boolean };
export interface CurtainSettings {
  hidden?: boolean;
  background?: string;
  showLogo?: boolean;
  brightness?: number;
  zoom?: number;
  position?: "center" | "left" | "right";
  size?: number;
  backgroundX?: number;
  backgroundY?: number;
  logoX?: number;
  logoY?: number;
  logoShadowOpacity?: number;
  logoShadowBlur?: number;
  finishDelay?: number;
  track?: GameTrack;
}
/** Andrea, 22 Dec: on the launch screens found in bulk the logo sits where he placed Assassin's Creed Unity's,
 *  at its size: on the left, half way down. */
const FOUND_LOGO = { x: 10, y: 50, size: 100 };

export function curtainLogoPlacement(settings?: CurtainSettings, automatic = false) {
  const legacyAnchor = settings?.position === "left" ? 0 : settings?.position === "right" ? 100 : 50;
  return {
    x: settings?.logoX ?? (automatic && !settings?.position ? FOUND_LOGO.x : legacyAnchor),
    y: settings?.logoY ?? FOUND_LOGO.y,
    size: settings?.size ?? FOUND_LOGO.size,
    shadow: settings?.logoShadowOpacity ?? (automatic ? 50 : 0),
    blur: settings?.logoShadowBlur ?? 40,
  };
}

type GameMedia = { curtain?: CurtainSettings; theme?: GameTrack };

declare module "./types" {
  interface AsterSettings {
    gameMedia?: Record<string, GameMedia>;
    gameThemeVolume?: number;
    gameThemeAppMix?: boolean;
    gameThemeNormalize?: boolean;
    /** Play the selected game's theme in the Home (default on). */
    gameThemeInHome?: boolean;
    /** Download the theme of a game once it is installed (default off). */
    gameThemeAfterInstall?: boolean;
    launchSoundbiteVolume?: number;
  }
}

export function gameThemeEffects(settings?: Pick<AsterSettings, "gameThemeNormalize" | "gameThemeAppMix">, track?: Pick<GameTrack, "normalize" | "surround">) {
  return {
    normalize: track?.normalize ?? settings?.gameThemeNormalize ?? true,
    surround: track?.surround ?? settings?.gameThemeAppMix ?? true,
  };
}

export function mediaVolume(value = 100) {
  return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : 100;
}

export function gameAudioGain(trackVolume: number, masterVolume?: number) {
  return mediaVolume(trackVolume) * mediaVolume(masterVolume) / 10000;
}

/** Settings → Game themes → "Remove current associations": takes away the themes that play from
 *  YouTube without a copy on this PC. Downloaded themes and audio files chosen by hand stay.
 *  Returns how many games lost their theme. */
export async function clearStreamingThemes() {
  const previous = useStore.getState().settings?.aster?.gameMedia ?? {};
  let removed = 0;
  const gameMedia = Object.fromEntries(Object.entries(previous).flatMap(([id, media]) => {
    const theme = media.theme;
    if (!theme || theme.downloaded || theme.kind !== "youtube") return [[id, media]];
    removed++;
    const { theme: _gone, ...rest } = media;
    return Object.keys(rest).length ? [[id, rest]] : [];
  }));
  if (removed) await patchAster({ gameMedia });
  return removed;
}

export async function persistGameMedia(id: string, patch: Partial<GameMedia>) {
  const previous = useStore.getState().settings?.aster?.gameMedia ?? {};
  const entry = { ...previous[id], ...patch };
  try {
    await patchAster({ gameMedia: { ...previous, [id]: entry } });
  } catch (error) {
    useStore.setState(({ settings }) => {
      const current = settings?.aster?.gameMedia;
      if (!settings || current?.[id] !== entry) return {};
      const gameMedia = { ...current };
      if (previous[id]) gameMedia[id] = previous[id];
      else delete gameMedia[id];
      return { settings: { ...settings, aster: { ...settings.aster, gameMedia } } };
    });
    throw error;
  }
}

export function saveGameMedia(id: string, patch: Partial<GameMedia>) {
  void persistGameMedia(id, patch).catch((error) => toast(errorText(error), "warn"));
}


export async function assignMissingGameTheme(id: string, theme: GameTrack, expected?: GameTrack) {
  const state = useStore.getState();
  if (!state.games.some((game) => game.id === id && game.kind !== "app" && !game.hidden)
    || state.settings?.aster?.gameMedia?.[id]?.theme !== expected) return false;
  const { volume, start, enabled, loop, normalize, surround } = expected ?? {};
  await persistGameMedia(id, { theme: { volume, start, enabled, normalize, surround, ...theme, loop: loop ?? theme.loop } });
  return true;
}

function audioLink(text: string): URL | null {
  try {
    const url = new URL(text);
    if (url.protocol === "https:" && !url.username && !url.password && text.length <= 4096) return url;
  } catch {
    return null;
  }
  return null;
}

export function youtubeVideoId(text: string): string | null {
  const url = audioLink(text);
  if (!url || url.port) return null;
  const [route, value] = url.pathname.split("/").filter(Boolean);
  const host = url.hostname;
  let id: string | null | undefined;
  if (host === "youtu.be") id = route;
  else if (["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com"].includes(host)) {
    if (route === "watch") id = url.searchParams.get("v");
    else if (["embed", "shorts", "live"].includes(route)) id = value;
  } else if (["youtube-nocookie.com", "www.youtube-nocookie.com"].includes(host) && route === "embed") id = value;
  return id && /^[\w-]{11}$/.test(id) ? id : null;
}

const directories = new Map<string, Promise<Set<string>>>();

const rescanned = new Set<string>();

function loadDirectory(folder: string, rescan = false): Promise<Set<string>> {
  const pending = directories.get(folder);
  if (pending && !rescan) return pending;
  if (rescan) rescanned.add(folder);
  const request = musicLibrary(folder, false, undefined, false, rescan)
    .then((tracks) => new Set(tracks.map((track) => track.path)))
    .catch((error) => { if (directories.get(folder) === request) directories.delete(folder); throw error; });
  directories.set(folder, request);
  return request;
}

/** The folder's saved library is read without scanning it; a file it does not list (put there since
 *  the last scan) has the folder scanned once in this session before it is given up. */
async function inDirectory(folder: string, src: string) {
  if ((await loadDirectory(folder)).has(src)) return true;
  if (rescanned.has(folder)) return false;
  return (await loadDirectory(folder, true)).has(src);
}

export function rememberTracks(folder: string, paths: string[]) {
  directories.set(folder, Promise.resolve(new Set(paths)));
}

let activeThemeDownloads = 0;
let removingThemes = false;

export async function withThemeDownload<T>(operation: () => Promise<T>) {
  if (removingThemes) throw new Error("Wait for theme removal to finish");
  activeThemeDownloads++;
  try { return await operation(); }
  finally { activeThemeDownloads--; }
}

export async function deleteDownloadedGameThemes(gameId?: string) {
  if (activeThemeDownloads > 0) throw new Error("Wait for the current theme download to finish");
  if (removingThemes) throw new Error("Wait for theme removal to finish");
  removingThemes = true;
  // Only themes: Launch Curtain soundbites have their own command in Settings.
  const themePaths = downloadedThemeSources(useStore.getState().settings?.aster?.gameMedia, gameId);
  const released = [...document.querySelectorAll<HTMLAudioElement>("audio[data-game-theme]")].flatMap((audio) => {
    const path = audio.dataset.gameTheme;
    const src = audio.getAttribute("src");
    if (!path || !src || !themePaths.has(path)) return [];
    const wasPlaying = !audio.paused;
    audio.pause();
    audio.removeAttribute("src");
    audio.load();
    return [{ audio, path, src, wasPlaying }];
  });
  let removed = new Set<string>();
  try {
    const result = await persistGameThemeRemoval(() => removeGameThemeDownloads(gameId));
    removed = new Set(result.themes.map(({ src }) => src));
    for (const folder of directories.keys()) {
      if (/\/game-themes\//i.test(folder.replaceAll("\\", "/"))) directories.delete(folder);
    }
    return result;
  } finally {
    removingThemes = false;
    for (const { audio, path, src, wasPlaying } of released) {
      if (!audio.isConnected || removed.has(path) || audio.hasAttribute("src")) continue;
      audio.setAttribute("src", src);
      if (wasPlaying) void audio.play().catch(() => {});
    }
  }
}

let removingSoundbites = false;

/** Clears every Launch Curtain soundbite downloaded from iiDB and deletes its files. Themes are kept. */
export async function deleteDownloadedSoundbites() {
  if (removingSoundbites) throw new Error("Wait for soundbite removal to finish");
  removingSoundbites = true;
  try {
    return await persistGameThemeRemoval(() => removeGameSoundbiteDownloads());
  } finally {
    removingSoundbites = false;
  }
}

const streams = new Map<string, { expires: number; job: ReturnType<typeof resolveYouTubeAudio> }>();
// Addresses the player could not open: the next request asks the backend for a new one instead of its kept copy.
const refused = new Set<string>();
export function forgetStream(id: string) {
  streams.delete(id);
  refused.add(id);
}

export function rememberStream(id: string) {
  const now = Date.now();
  const cached = streams.get(id);
  if (cached && now < cached.expires) return cached.job;
  for (const [key, entry] of streams) {
    if (now >= entry.expires) streams.delete(key);
  }
  const fresh = refused.delete(id);
  const job = resolveYouTubeAudio(id, fresh).catch((error) => {
    if (streams.get(id)?.job === job) streams.delete(id);
    throw error;
  });
  streams.set(id, { expires: now + 15 * 60 * 1000, job });
  return job;
}

const streamCached = (id: string) => {
  const cached = streams.get(id);
  return !!cached && Date.now() < cached.expires;
};

// The extractor resolves two videos at a time, first come first served, and a resolution cannot
// be called back once it started. Themes of games the user only passed over must not queue ahead
// of the one they stopped on: at most two theme resolutions run, and only the latest request waits
// for a free slot (an older waiting one gives up).
const THEME_SLOTS = 2;
let themeResolving = 0;
let themeWaiting: { start: () => void; give: () => void } | undefined;

function abortError() {
  return new DOMException("Theme no longer wanted", "AbortError");
}

function releaseThemeSlot() {
  themeResolving--;
  const next = themeWaiting;
  themeWaiting = undefined;
  next?.start();
}

function themeStream(video: string, signal: AbortSignal) {
  if (signal.aborted) return Promise.reject(abortError());
  if (streamCached(video)) return rememberStream(video);
  return new Promise<Awaited<ReturnType<typeof resolveYouTubeAudio>>>((resolve, reject) => {
    const start = () => {
      if (signal.aborted) { reject(abortError()); return; }
      themeResolving++;
      const job = rememberStream(video);
      void job.then(releaseThemeSlot, releaseThemeSlot);
      job.then(resolve, reject);
    };
    if (themeResolving < THEME_SLOTS || streamCached(video)) { start(); return; }
    themeWaiting?.give();
    const waiting = {
      start,
      give: () => reject(abortError()),
    };
    themeWaiting = waiting;
    signal.addEventListener("abort", () => {
      if (themeWaiting !== waiting) return;
      themeWaiting = undefined;
      waiting.give();
    }, { once: true });
  });
}

/** `signal`: a theme the player may stop wanting (the selection moved on); it then yields its place to newer requests. */
export async function resolveGameAudioSrc(src: string, folder?: string, directLocalFile = false, signal?: AbortSignal): Promise<string | null> {
  if (directLocalFile) return toSrc((await musicFile(src)).path);
  const video = !folder ? youtubeVideoId(src) : null;
  if (video) return (await (signal ? themeStream(video, signal) : rememberStream(video))).url;
  if (folder && !(await inDirectory(folder, src))) return null;
  return toSrc(src);
}

/** Load the beginning of a candidate with the same media element and CORS mode used for playback. */
export function verifyAudioSource(source: string | null, local: boolean, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) return Promise.reject(abortError());
  const unreadable = () => new Error("Could not play this track");
  if (!source) return Promise.reject(unreadable());
  return new Promise((resolve, reject) => {
    const audio = new Audio();
    const timer = window.setTimeout(failed, local ? 8000 : 15000);
    function finish(error?: Error) {
      window.clearTimeout(timer);
      signal?.removeEventListener("abort", aborted);
      audio.onloadeddata = null;
      audio.onerror = null;
      audio.removeAttribute("src");
      audio.load();
      if (error) reject(error);
      else resolve();
    }
    function failed() { finish(unreadable()); }
    function aborted() { finish(abortError()); }
    audio.onloadeddata = () => finish();
    audio.onerror = failed;
    signal?.addEventListener("abort", aborted, { once: true });
    audio.preload = "auto";
    if (local) audio.crossOrigin = "anonymous";
    audio.src = source;
  });
}

/** `onLength`: how many ms of a non-looping track are left to play once it starts (the launch curtain waits for it). */
export function useGameAudio(track: GameTrack | undefined, active: boolean, masterVolume?: number, onFailure?: () => void,
  onLength?: (remainingMs: number) => void) {
  const src = track?.src;
  const folder = track?.folder;
  const volume = gameAudioGain(track?.volume ?? 50, masterVolume);
  const start = track?.start ?? 0;
  const loop = track?.loop ?? false;
  const player = useRef<HTMLAudioElement | null>(null);
  const latestVolume = useRef(volume);
  latestVolume.current = volume;
  const playing = active && volume > 0;

  useEffect(() => { if (player.current) player.current.volume = volume; }, [volume]);

  useEffect(() => {
    if (!src || !playing) return;

    let audio: HTMLAudioElement | undefined;
    let canceled = false;
    let reported = false;
    let watch: number | undefined;
    // The launch soundbite (it reports its length): Andrea, 11 Dec (E81), it was still cut. Once it plays it
    // finishes, whatever the launch screen does meanwhile, and what happens to it goes to the log.
    const launchSound = !!onLength && !loop;
    const report = () => {
      if (canceled || reported || !audio || !onLength || loop || !Number.isFinite(audio.duration) || audio.duration <= 0) return;
      reported = true;
      const remaining = Math.max(0, (audio.duration - audio.currentTime) * 1000 / (audio.playbackRate || 1));
      api.log("info", `launch soundbite: playing, ${Math.round(remaining)} ms left of ${Math.round(audio.duration * 1000)} ms`);
      onLength(remaining);
    };
    const release = (target: HTMLAudioElement) => {
      target.pause();
      target.removeAttribute("src");
      target.load();
      if (player.current === target) player.current = null;
    };
    const stop = () => {
      if (!audio) return;
      const current = audio;
      if (launchSound && !current.paused && !current.ended) {
        // Plays to its end, never past the 30 s the curtain allows.
        const left = Math.min(30, Math.max(0, current.duration - current.currentTime || 30));
        const done = window.setTimeout(() => release(current), left * 1000 + 250);
        current.addEventListener("ended", () => { window.clearTimeout(done); release(current); }, { once: true });
        return;
      }
      if (launchSound && current.currentTime > 0 && !current.ended) {
        api.log("warn", `launch soundbite: stopped at ${Math.round(current.currentTime * 1000)} of ${Math.round(current.duration * 1000)} ms`);
      }
      release(current);
    };

    async function play() {
      if (!src) return;
      const url = await resolveGameAudioSrc(src, folder);
      if (!url) throw new Error("Track unavailable");
      if (canceled) return;
      audio = new Audio();
      player.current = audio;
      audio.volume = latestVolume.current;
      audio.preload = "auto";
      audio.addEventListener("loadedmetadata", () => {
        if (audio && start > 0 && start < audio.duration) audio.currentTime = start;
      }, { once: true });
      if (loop) {
        audio.addEventListener("ended", () => {
          if (!audio || canceled) return;
          audio.currentTime = start < audio.duration ? start : 0;
          void audio.play().catch(() => { if (!canceled) onFailure?.(); });
        });
      }
      if (launchSound) {
        audio.addEventListener("pause", () => {
          if (audio && !audio.ended && audio.getAttribute("src")) api.log("warn", `launch soundbite: paused by the system at ${Math.round(audio.currentTime * 1000)} ms`);
        });
        audio.addEventListener("ended", () => api.log("info", "launch soundbite: ended"), { once: true });
      }
      audio.src = url;
      await audio.play();
      if (canceled) return;
      if (launchSound) {
        // The first durationchange can precede loadedmetadata and the user's
        // starting offset. Count from playback, including a late duration.
        audio.addEventListener("durationchange", report);
        report();
        // In R144 it neither ended nor paused, yet it was heard cut: check that it really moves on.
        const element = audio;
        const began = performance.now();
        const at = element.currentTime;
        const check = (label: string) => {
          if (element.ended || !element.getAttribute("src")) return;
          api.log("info", `launch soundbite: ${label}, position ${Math.round((element.currentTime - at) * 1000)} ms after ${Math.round(performance.now() - began)} ms, paused=${element.paused} ready=${element.readyState} network=${element.networkState}`);
        };
        window.setTimeout(() => check("check"), 1500);
        if (Number.isFinite(element.duration)) window.setTimeout(() => check("still not ended"), (element.duration - at) * 1000 + 800);
        // E94: a game that takes the audio output for itself stops the soundbite where it is. The curtain must
        // not wait for a sound nobody hears: 700 ms without moving and the curtain is told it is over.
        let last = element.currentTime;
        let still = 0;
        watch = window.setInterval(() => {
          if (canceled || element.ended || element.paused || !element.getAttribute("src")) { window.clearInterval(watch); return; }
          if (element.currentTime !== last) { last = element.currentTime; still = 0; return; }
          still += 250;
          if (still < 700) return;
          window.clearInterval(watch);
          api.log("warn", `launch soundbite: no longer moving at ${Math.round(element.currentTime * 1000)} ms (audio output taken?): the curtain stops waiting`);
          onLength?.(0);
        }, 250);
        element.addEventListener("emptied", () => window.clearInterval(watch), { once: true });
      }
    }
    void play().catch(() => { if (!canceled) onFailure?.(); });
    return () => { canceled = true; window.clearInterval(watch); stop(); };
  }, [playing, folder, loop, onFailure, onLength, src, start]);
}
