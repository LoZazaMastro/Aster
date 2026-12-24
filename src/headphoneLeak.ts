import { create } from "zustand";
import { api, isTauri } from "./api";
import { downloadYouTubeAudio } from "./asterApi";
import { resolveGameAudioSrc } from "./gameMedia";
import { headphoneChain } from "./sound";

/**
 * The song Aster listens to on the Music step of setup, heard from outside its headphones.
 * The track is fetched ahead (setup starts it a few steps before) and kept as a local file, since
 * only a local file can be filtered; without it (offline or failed) nothing plays.
 */
const TRACK = "AGr3TQ7xKk4";
const CACHE = "aster-setup-music";
/** Levels into the earcup filter: the real song is mastered loud, the loop is not. */
// Dec 1: ×2, then +400%, then −30% (0.7 → 0.49). Dec 9, request 155: −30% again (0.49 × 0.7 = 0.343).
// The beat that moves the earcups is read before this level, so it keeps its strength.
const SONG_LEVEL = .343 * .60;

/** While Aster's headphones play, Aster's own background music steps aside (InterfaceMusic). */
const useLeak = create(() => ({ playing: false, paused: false, resting: false, step: false }));
/** Andrea, 22 Dec: with the song paused, Aster's own background music takes its place, and leaves again when the song resumes. */
export const useHeadphoneLeakPlaying = () => useLeak((state) => state.playing);
/** Issue #22 («is there a way to stop the music?») and Andrea, 22 Dec: R3 stops the song and plays it again. */
export const useHeadphoneSongPaused = () => useLeak((state) => state.paused);
export const toggleHeadphoneSong = () => {
  useLeak.setState((state) => ({ paused: !state.paused }));
  void api.log("info", "Setup music: " + (useLeak.getState().paused ? "paused by the player" : "resumed by the player"));
};
/** The song is not heard: paused, or resting while Aster reads a music library. */
export const useHeadphoneSongSilent = () => useLeak((state) => state.paused || state.resting);
export const restHeadphoneSong = (resting: boolean) => useLeak.setState({ resting });
export const headphoneStep = (step: boolean) => useLeak.setState(step ? { step } : { step, resting: false });
/** The background music fades out and back in over this time around the headphones. */
export const HEADPHONE_DUCK_MS = 700;

let track: Promise<string | null> | null = null;
/** Why the song didn't play goes to Aster's log, so a silent Music step can be explained. */
const note = (why: string) => api.log("warn", "Setup music: " + why);
let trackUrl: string | null = null;

/** Where the song was kept the last time: reused instead of downloading it again. */
const KEPT = "aster.setupMusic.file";

function keptSong(): Promise<string | null> {
  try {
    const kept = JSON.parse(localStorage.getItem(KEPT) ?? "null") as { path?: string; folder?: string } | null;
    if (!kept?.path) return Promise.resolve(null);
    return resolveGameAudioSrc(kept.path, kept.folder, true).catch(() => null);
  } catch { return Promise.resolve(null); }
}

/** Starts fetching the song (once): from the copy kept by an earlier run, else from YouTube. */
export function preloadHeadphoneSong() {
  if (!isTauri || track) return;
  track = keptSong().then((url) => url ?? downloadYouTubeAudio(TRACK, CACHE)
    .then(({ path, folder }) => {
      try { localStorage.setItem(KEPT, JSON.stringify({ path, folder })); } catch { /* storage unavailable */ }
      return resolveGameAudioSrc(path, folder, true);
    }))
    .then((url) => { trackUrl = url; if (!url) note("no playable file"); return url; })
    .catch((error) => { note("download failed: " + String(error)); return null; });
}

/** Plays the song through the earcups; `onBeat` reports what is heard. Returns stop.
 *  Without the song (offline, download or playback failed) nothing plays: Aster's own background
 *  music simply goes on, since the earcups only duck it while the song is really heard. */
export function startHeadphoneLeak(onBeat?: (strength: number) => void): () => void {
  preloadHeadphoneSong();
  let stopped = false;
  let chain: ReturnType<typeof headphoneChain> = null;
  let stopSource = () => {};

  const song = (url: string) => {
    chain = headphoneChain(SONG_LEVEL, onBeat);
    if (!chain) { note("sound output off or page hidden"); return; }
    const audio = new Audio();
    audio.crossOrigin = "anonymous";
    audio.loop = true;
    audio.preload = "auto";
    audio.src = url;
    const node = chain.context.createMediaElementSource(audio);
    node.connect(chain.input);
    stopSource = () => {
      window.setTimeout(() => { audio.pause(); node.disconnect(); audio.removeAttribute("src"); audio.load(); }, 450);
    };
    void audio.play().then(() => {
      if (!stopped) useLeak.setState({ playing: true });
    }, (error) => {
      note("playback failed: " + String(error) + (audio.error ? ` (media error ${audio.error.code})` : ""));
      // The file didn't play: silence, and the background music stays.
      stopSource(); chain?.dispose(); chain = null;
    });
  };

  if (trackUrl) song(trackUrl);
  else void (track ?? Promise.resolve(null)).then((url) => { if (!stopped && url) song(url); });
  return () => {
    stopped = true;
    stopSource();
    chain?.dispose();
    useLeak.setState({ playing: false });
  };
}
