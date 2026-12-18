import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./api";
import { fadeLocalMusicForPreview, pauseLocalMusicForPreview } from "./music";
import { youtubeMusicPlayer } from "./youtubeMusic";
import type { MusicStartSource } from "./userMusicCore";
import { isLocalMusicPlaying, onUserMusicStarted } from "./userMusicPlayback";

type Restore = (fadeMs: number, current: () => boolean) => Promise<void>;
type Playback = { title: string; artist: string; album?: string | null; playing: boolean };
type ManagedPlayer = (action?: "pause" | "play") => Promise<Playback | null>;
type HeldAudio = { restore: Restore[]; ready: boolean };
type SetGain = (gain: number) => Promise<void>;
const previewGain = (player: "spotify" | "youtubeMusic") => (gain: number) => invoke<void>("music_preview_gain", { player, gain });

const managedPlayers = [
  { source: "spotify", player: (action?: "pause" | "play") => invoke<Playback | null>("spotify_connect_media", { action: action ?? null, includeCover: false }), gain: previewGain("spotify") },
  { source: "youtubeMusic", player: (action?: "pause" | "play") => youtubeMusicPlayer(action ? { action } : undefined), gain: previewGain("youtubeMusic") },
] as const;

const CINEMA_MUSIC_FADE = 320;
const usePreview = create(() => ({ active: false, fadeMs: 240, cinema: false }));
export const useGameThemePreviewActive = () => usePreview((state) => state.active);
export const useCinemaMusicHold = () => usePreview((state) => state.cinema);

export const useMusicResumeFade = () => usePreview(state => state.fadeMs);

let owner: { interrupt: () => void } | undefined;
let cinema: { interrupt: () => void } | undefined;
let newsHeld = false;
let siteHeld = false;
let resumeFade = 0;
const occupied = () => !!owner || newsHeld || siteHeld || !!cinema;
const cinemaOnly = () => !!cinema && !owner && !newsHeld && !siteHeld;
let preparing: Promise<HeldAudio> | undefined;
// The user started music while something held theirs: drop what was held instead of resuming it.
let takenOver = false;
// Match each automatic resume to the next start of that player, rather than suppressing every source.
const automaticResumes = new Map<MusicStartSource, number>();
const expectResume = (source: MusicStartSource) => automaticResumes.set(source, performance.now() + 1500);
let userPlaybackGeneration = 0;
let restoring: Promise<Restore[]> = Promise.resolve([]);

const identity = (track: Playback) => JSON.stringify([track.title, track.artist, track.album ?? ""]);

async function rampGain(gain: SetGain, from: number, to: number, ms: number, current: () => boolean) {
  const start = performance.now();
  while (current()) {
    const fraction = Math.min(1, (performance.now() - start) / ms);
    await gain(Math.max(0, Math.min(1, from + (to - from) * fraction)));
    if (fraction === 1) return;
    await new Promise(resolve => setTimeout(resolve, 45));
  }
}

async function pauseRemote(source: MusicStartSource, player: ManagedPlayer, gain: SetGain, restore: Restore[], fade: boolean) {
  const before = await player().catch(() => null);
  if (!occupied() || !before?.playing || !before.title) return;
  const key = identity(before);
  const resume: Restore = async (fadeMs, stillWanted) => {
    const current = await player();
    if (!stillWanted() || !current || current.playing || identity(current) !== key) return;
    if (!fadeMs) { expectResume(source); await player("play"); return; }
    try {
      await gain(0);
      if (!stillWanted()) return;
      expectResume(source);
      await player("play");
      await rampGain(gain, 0, 1, fadeMs, stillWanted);
    } finally {
      await gain(1).catch(() => undefined);
    }
  };
  try {
    if (fade) await rampGain(gain, 1, 0, CINEMA_MUSIC_FADE, () => cinemaOnly() && !takenOver);
    if (!occupied() || takenOver) return;
    const current = fade ? await player() : before;
    if (!occupied() || takenOver || !current?.playing || identity(current) !== key) return;
    await player("pause");
    restore.push(resume);
    // The Spotify transport queues the request. Keep its temporary gain until the receiver confirms the pause.
    const deadline = performance.now() + 1200;
    do {
      if (takenOver || !(await player())?.playing) return;
      await new Promise<void>((resolve) => window.setTimeout(resolve, 45));
    } while (performance.now() < deadline);
    throw new Error("Playback did not pause");
  } finally {
    if (fade) await gain(1).catch(() => undefined);
  }
}

async function holdAudio(restore: Restore[]): Promise<HeldAudio> {
  if (!occupied()) return { restore, ready: true };
  const fade = cinemaOnly();
  const localPause = fade
    ? fadeLocalMusicForPreview(CINEMA_MUSIC_FADE, () => occupied() && !takenOver, cinemaOnly)
    : Promise.resolve(pauseLocalMusicForPreview());
  // The soundtrack owns its own fade. Other media requests still pause it right away.
  if (!fade) pauseSoundtrack();
  const remotePause = isTauri ? Promise.allSettled(managedPlayers.map(({ source, player, gain }) => pauseRemote(source, player, gain, restore, fade))) : [];
  const local = await localPause;
  if (local) restore.push((fadeMs, current) => current() ? local(fadeMs, () => expectResume("local")) : Promise.resolve());
  const outcomes = await remotePause;
  return { restore, ready: outcomes.every((outcome) => outcome.status === "fulfilled") };
}

function pauseSoundtrack() {
  for (const audio of document.querySelectorAll<HTMLAudioElement>("audio[data-interface-music]")) {
    if (!audio.paused && !audio.ended) audio.pause();
  }
}

export function claimGameThemePreview(interrupt: () => void) {
  const previous = owner;
  const claim = { interrupt };
  owner = claim;
  interruptCinema();
  usePreview.setState({ active: true, fadeMs: newsHeld || cinema ? 450 : 240, cinema: false });
  pauseSoundtrack();
  preparing ??= restoring.then(holdAudio);
  previous?.interrupt();
  const ready = preparing.then((held) => held.ready && owner === claim);
  return {
    ready,
    isCurrent: () => owner === claim,
    release() {
      if (owner !== claim) return;
      owner = undefined;
      musicHoldChanged();
    },
  };
}

function releaseIfIdle() {
  queueMicrotask(() => {
    if (occupied() || !preparing) return;
    const held = preparing;
    preparing = undefined;
    const discard = takenOver;
    takenOver = false;
    const generation = userPlaybackGeneration;
    const samePlayback = () => userPlaybackGeneration === generation;
    restoring = held.then(async ({ restore }) => {
      if (discard || !samePlayback() || isLocalMusicPlaying()) return [];
      if (occupied()) return restore;
      const fadeMs = resumeFade;
      resumeFade = 0;
      await Promise.allSettled(restore.map(resume => resume(fadeMs, () => samePlayback() && !occupied())));
      return samePlayback() && occupied() ? restore : [];
    }, () => []).finally(() => {
      if (!occupied() && !preparing) usePreview.setState({ active: false, fadeMs: 240, cinema: false });
    });
  });
}

export function holdNewsMusic(playing: boolean) {
  if (newsHeld === playing) return;
  newsHeld = playing;
  if (playing) {
    interruptCinema();
    resumeFade = 450;
    usePreview.setState({ active: true, fadeMs: 450, cinema: false });
    pauseSoundtrack();
    preparing ??= restoring.then(holdAudio);
  } else musicHoldChanged();
}

/** Andrea, 14 Dec: while the YouTube app is open the music stops (Aster's own, Spotify, YouTube Music), as it
 *  does for a film in Stremio, and comes back when the app is closed. */
export function holdSiteMusic(open: boolean) {
  if (siteHeld === open) return;
  siteHeld = open;
  if (open) {
    interruptCinema();
    resumeFade = 450;
    usePreview.setState({ active: true, fadeMs: 450, cinema: false });
    pauseSoundtrack();
    preparing ??= restoring.then(holdAudio);
  } else musicHoldChanged();
}

function musicHoldChanged() {
  if (occupied()) usePreview.setState({ cinema: cinemaOnly() });
  else releaseIfIdle();
}

function interruptCinema() {
  const claim = cinema;
  cinema = undefined;
  claim?.interrupt();
}

/** Music is playing: Aster's own, its Spotify or YouTube Music, or any other program (Spotify's desktop app,
 *  a browser) through Windows' media controls. */
export async function listeningToMusic(): Promise<boolean> {
  if (isLocalMusicPlaying()) return true;
  if (!isTauri) return false;
  const checks = await Promise.allSettled([
    invoke<boolean>("other_media_playing"),
    ...managedPlayers.map(({ player }) => player().then((playback) => !!playback?.playing)),
  ]);
  return checks.some((check) => check.status === "fulfilled" && check.value);
}

const MUSIC_WATCH = 1500;
type Lease = { ready: Promise<boolean>; isCurrent?: () => boolean; release(): void };

/** Andrea: «Se sto ascoltando la musica i trailer devono rimanere muti», in Cinema and on a game's page.
 *  A trailer gets its sound only when no music is playing, and goes silent if music starts while it plays;
 *  the music itself is never paused for a trailer. */
function trailerLease(claim: (interrupt: () => void) => Lease, interrupt: () => void) {
  let lease: Lease | undefined;
  let dropped = false;
  let watch = 0;
  const stop = () => { window.clearInterval(watch); watch = 0; };
  const ready = listeningToMusic().then((listening) => {
    if (listening || dropped) return false;
    lease = claim(() => { stop(); interrupt(); });
    return lease.ready.then((granted) => {
      if (granted && !dropped) {
        watch = window.setInterval(() => {
          if (dropped) return stop();
          if (!isTauri) return;
          void invoke<boolean>("other_media_playing").then((playing) => {
            if (!playing || dropped || !watch) return;
            stop();
            interrupt();
          }, () => {});
        }, MUSIC_WATCH);
      }
      return granted;
    });
  }, () => false);
  return {
    ready,
    isCurrent: () => !dropped && !!lease && (lease.isCurrent?.() ?? true),
    release() { dropped = true; stop(); lease?.release(); },
  };
}

/** The trailer on a game's page. */
export const claimTrailerAudio = (interrupt: () => void) => trailerLease(claimGameThemePreview, interrupt);

export const claimCinemaAudio = (interrupt: () => void) => trailerLease(claimCinemaAudioNow, interrupt);

function claimCinemaAudioNow(interrupt: () => void): Lease {
  if (owner || newsHeld) return { ready: Promise.resolve(false), release() {} };
  interruptCinema();
  const claim = { interrupt };
  cinema = claim;
  resumeFade = 450;
  usePreview.setState({ active: true, fadeMs: 450, cinema: cinemaOnly() });
  preparing ??= restoring.then(holdAudio);
  return {
    ready: Promise.all([preparing, new Promise(resolve => setTimeout(resolve, CINEMA_MUSIC_FADE))])
      .then(([held]) => held.ready && cinema === claim && cinemaOnly() && !takenOver),
    release() {
      if (cinema !== claim) return;
      cinema = undefined;
      musicHoldChanged();
    },
  };
}

// Music the user starts wins over a preview or trailer: it stops (a trailer goes silent) at once.
onUserMusicStarted((source) => {
  const expected = automaticResumes.get(source);
  automaticResumes.delete(source);
  if (expected !== undefined && expected > performance.now()) return;
  userPlaybackGeneration++;
  if (!preparing) return;
  takenOver = true;
  owner?.interrupt();
  interruptCinema();
  musicHoldChanged();
});
