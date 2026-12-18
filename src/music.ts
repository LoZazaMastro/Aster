import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isTauri, toSrc } from "./api";
import { AUDIO_ENDPOINT_CHANGE } from "./interfaceMusic";
import { useStore } from "./store";
import { decodedChannelCount, stereoSurround, surroundChannels } from "./themeMix";
import type { Track } from "./asterApi";
import type { MusicRepeat } from "./musicPlayer";
import { connectSpeakerOutput, readSpeakerLevels } from "./speakerCalibration";
import { connectMusicEqualizer, getMusicEqualizer } from "./musicEqualizer";

const audio = new Audio();
audio.preload = "metadata";
audio.crossOrigin = "anonymous";

function savedLocalVolume() {
  try {
    const saved = localStorage.getItem("aster.localMusicVolume");
    if (saved !== null && saved.trim() && Number.isFinite(Number(saved))) return Math.max(0, Math.min(100, Number(saved)));
  } catch {}
  return 75;
}

export const useMusic = create(() => ({
  queue: [] as Track[],
  index: -1,
  playing: false,
  elapsed: 0,
  duration: 0,
  volume: savedLocalVolume(),
  shuffle: false,
  repeat: "off" as MusicRepeat,
  error: false,
  fullscreen: false,
  stageProvider: undefined as "local" | "spotify" | "youtubeMusic" | undefined,
  /** True once the player has actually played in this session (a restored track doesn't count). */
  engaged: false,
}));

let trackHistory: number[] = [];
let historyPosition = -1;
let shuffleSequence: number[] = [];
let playbackRevision = 0;
const lastPlayedKey = "aster.localMusic.lastPlayedPath";

export function restoreLastPlayedTrack(tracks: Track[]) {
  if (useMusic.getState().index >= 0) return;
  let path: string | null;
  try { path = localStorage.getItem(lastPlayedKey); } catch { return; }
  if (!path) return;
  const index = tracks.findIndex(track => track.path.toLowerCase() === path.toLowerCase());
  if (index < 0) return;
  startTrack(tracks, index, false);
  // The position inside the song is not kept (Andrea, 7 December): drop the one an earlier build saved.
  try { localStorage.removeItem("aster.localMusic.lastPosition"); } catch {}
}


audio.volume = useMusic.getState().volume / 100;
audio.addEventListener("play", () => useMusic.setState({ playing: true, error: false, engaged: true }));
let localPlaybackClaimed = false;
audio.addEventListener("pause", () => {
  localPlaybackClaimed = false;
  useMusic.setState({ playing: false });
});
audio.addEventListener("loadstart", () => { localPlaybackClaimed = false; });
if (isTauri) {
  const unsubscribe = listen<"spotify" | "youtubeMusic">("aster:external-music-playing", ({ payload }) => {
    if (payload === "spotify" || payload === "youtubeMusic") stopTrack();
  });
  void unsubscribe.catch(() => {});
  if (import.meta.hot) import.meta.hot.dispose(() => { void unsubscribe.then(remove => remove()).catch(() => {}); });
}
audio.addEventListener("playing", () => {
  if (audio.paused) return;
  if (isTauri && !localPlaybackClaimed) {
    localPlaybackClaimed = true;
    void invoke("music_local_started").catch(() => { localPlaybackClaimed = false; });
  }
  const { queue, index } = useMusic.getState();
  if (queue[index] && audio.currentSrc === audio.src) {
    try { localStorage.setItem(lastPlayedKey, queue[index].path); } catch {}
  }
});
audio.addEventListener("timeupdate", () => {
  useMusic.setState({ elapsed: audio.currentTime });
});
audio.addEventListener("durationchange", () => useMusic.setState({ duration: Number.isFinite(audio.duration) ? audio.duration : 0 }));
// A file that can't be played doesn't stop the music: the queue moves on. After three in a
// row (a drive unplugged, say) it stops instead of running through the whole library.
let unplayable = 0;
audio.addEventListener("playing", () => { unplayable = 0; });
audio.addEventListener("error", () => {
  if (!audio.hasAttribute("src")) return;
  const s = useMusic.getState();
  if (s.playing && s.queue.length > 1 && ++unplayable < 3) {
    const revision = playbackRevision;
    skipTrack(1, true);
    if (revision !== playbackRevision) return;
  }
  unplayable = 0;
  useMusic.setState({ playing: false, error: true });
});
audio.addEventListener("ended", () => {
  const s = useMusic.getState();
  if (s.repeat === "one") startTrack(s.queue, s.index);
  else skipTrack(1, true);
});

function createShuffleSequence(count: number) {
  const indices = Array.from({ length: count }, (_, index) => index);
  for (let last = indices.length - 1; last > 0; last--) {
    const other = Math.floor(Math.random() * (last + 1));
    [indices[other], indices[last]] = [indices[last], indices[other]];
  }
  return indices;
}

export function upcomingTrackIndices(count: number, current: number, shuffle: boolean) {
  if (current < 0) return [];
  if (!shuffle) return Array.from({ length: Math.max(0, count - current - 1) }, (_, offset) => current + offset + 1);
  return [...new Set([...trackHistory.slice(historyPosition + 1), ...shuffleSequence])]
    .filter((index) => index !== current && index >= 0 && index < count);
}

function recordTrack(index: number) {
  if (trackHistory[historyPosition] === index) return;
  trackHistory = [...trackHistory.slice(0, historyPosition + 1), index];
  historyPosition = trackHistory.length - 1;
}

function loadTrack(queue: Track[], index: number, play: boolean) {
  const track = queue[index];
  if (!track) return;
  const revision = ++playbackRevision;
  if (useMusic.getState().shuffle) shuffleSequence = shuffleSequence.filter((candidate) => candidate !== index);
  if (!play) audio.pause();
  useMusic.setState({ queue, index, elapsed: 0, duration: 0, error: false });
  audio.src = toSrc(track.path);
  if (play && getMusicEqualizer().enabled) void startMusicAnalysis().catch(() => {});
  if (play) void audio.play().catch(() => {
    if (revision === playbackRevision) useMusic.setState({ error: true, playing: false });
  });
}

export function startTrack(queue: Track[], index: number, play = true) {
  if (!queue[index]) return;
  if (useMusic.getState().queue !== queue) {
    trackHistory = [];
    historyPosition = -1;
    shuffleSequence = useMusic.getState().shuffle ? createShuffleSequence(queue.length) : [];
  }
  recordTrack(index);
  loadTrack(queue, index, play);
}

export function selectQueuedTrack(index: number) {
  startTrack(useMusic.getState().queue, index);
}


export function toggleTrack() {
  if (!audio.getAttribute("src")) return;
  if (audio.paused) void audio.play().catch(() => useMusic.setState({ error: true }));
  else audio.pause();
}

export function stopTrack() {
  audio.pause();
}

export function pauseLocalMusicForPreview() {
  if (audio.paused || audio.ended) return undefined;
  const revision = playbackRevision;
  audio.pause();
  return async (fadeMs = 0, beforePlay?: () => void) => {
    if (revision !== playbackRevision || !audio.paused || audio.ended) return;
    if (!fadeMs) { beforePlay?.(); await audio.play(); return; }
    const preference = useMusic.getState().volume;
    const target = preference / 100;
    let applied = 0;
    audio.volume = applied;
    try {
      beforePlay?.();
      await audio.play();
      const start = performance.now();
      while (revision === playbackRevision && !audio.paused && audio.volume === applied && useMusic.getState().volume === preference) {
        const fraction = Math.min(1, (performance.now() - start) / fadeMs);
        audio.volume = applied = target * fraction;
        if (fraction === 1) break;
        await new Promise(resolve => setTimeout(resolve, 30));
      }
    } finally {
      if (audio.volume === applied) audio.volume = useMusic.getState().volume / 100;
    }
  };
}

export async function fadeLocalMusicForPreview(ms: number, stillHeld: () => boolean, shouldFade: () => boolean) {
  if (audio.paused || audio.ended) return undefined;
  const revision = playbackRevision;
  const started = performance.now();
  const currentTrack = () => revision === playbackRevision && !audio.paused && !audio.ended;
  while (currentTrack() && stillHeld() && shouldFade()) {
    const remaining = Math.max(0, 1 - (performance.now() - started) / ms);
    audio.volume = useMusic.getState().volume / 100 * remaining;
    if (!remaining) break;
    await new Promise(resolve => setTimeout(resolve, 30));
  }
  const restore = currentTrack() && stillHeld() ? pauseLocalMusicForPreview() : undefined;
  audio.volume = useMusic.getState().volume / 100;
  return restore;
}

export function skipTrack(step: number, automatic = false) {
  const { queue, index, shuffle, repeat } = useMusic.getState();
  if (index < 0 || !queue.length || step === 0) return;
  const direction = Math.sign(step);
  const known = trackHistory[historyPosition + direction];
  if (known !== undefined && (direction < 0 || shuffle) &&
    (direction < 0 || known === upcomingTrackIndices(queue.length, index, shuffle)[0])) {
    historyPosition += direction;
    loadTrack(queue, known, true);
    return;
  }
  if (shuffle && direction < 0) {
    if ((audio.currentTime || 0) > 0) seekMusic(0);
    return;
  }
  let next = (index + direction + queue.length) % queue.length;
  if (shuffle && queue.length > 1) {
    const candidates = upcomingTrackIndices(queue.length, index, true);
    if (candidates.length) next = candidates[0];
    else {
      if (automatic && repeat !== "all") return;
      trackHistory = [index];
      historyPosition = 0;
      shuffleSequence = createShuffleSequence(queue.length);
      next = shuffleSequence.find((candidate) => candidate !== index)!;
    }
  } else if (automatic && repeat !== "all" && index + direction >= queue.length) return;
  startTrack(queue, next);
}

export function seekMusic(seconds: number) {
  if (Number.isFinite(audio.duration)) audio.currentTime = Math.max(0, Math.min(audio.duration, seconds));
}

export function jumpTrack(seconds: number) {
  seekMusic(audio.currentTime + seconds);
}

/** Exact position of the local player, for views that follow the song frame by frame. */
export const localMusicPosition = () => audio.currentTime || 0;

export const openMusicStage = () => useMusic.setState({ fullscreen: true, stageProvider: undefined });
export const openLocalMusicStage = () => useMusic.setState({ fullscreen: true, stageProvider: "local" });
export const openSpotifyStage = () => useMusic.setState({ fullscreen: true, stageProvider: "spotify" });
export const openYouTubeMusicStage = () => useMusic.setState({ fullscreen: true, stageProvider: "youtubeMusic" });
export const closeMusicStage = () => useMusic.setState({ fullscreen: false, stageProvider: undefined });

let audioContext: AudioContext | undefined;
let analyser: AnalyserNode | undefined;
let mediaSource: MediaElementAudioSourceNode | undefined;
let updateEqualizer: ReturnType<typeof connectMusicEqualizer> | undefined;
let frequencyBins = new Uint8Array(0);
let upmixRequest = 0;
let surroundNodes: AudioNode[] = [];
let disconnectOutput: (() => void) | undefined;

function routeDirect() {
  const destination = audioContext?.destination;
  if (!destination || !analyser || !disconnectOutput) return;
  disconnectOutput();
  disconnectOutput = undefined;
  analyser.disconnect();
  surroundNodes.forEach((node) => node.disconnect());
  surroundNodes = [];
  destination.channelCount = Math.min(2, destination.maxChannelCount);
  destination.channelInterpretation = "speakers";
  analyser.connect(destination);
}

async function applyMusicUpmix() {
  const request = ++upmixRequest;
  if (!isTauri || audio.paused) return;
  const source = audio.currentSrc || audio.src;
  if (!source) return;

  const context = audioContext ??= new AudioContext();
  const [calibration, available] = await Promise.all([
    readSpeakerLevels().catch(() => undefined),
    useStore.getState().settings?.aster?.musicAppMix === false ? 0 as const : surroundChannels(context.destination),
  ]);
  if (request !== upmixRequest || audio.paused) return;
  if (!available && !calibration?.software) { routeDirect(); return; }
  await startMusicAnalysis();
  if (!analyser || request !== upmixRequest || audio.paused) return;
  const destination = context.destination;
  routeDirect();
  if (calibration?.software) {
    // Keep trims active while a long track is being decoded for optional stereo upmix.
    const outputChannels = Math.min(calibration.levels.length, destination.maxChannelCount);
    destination.channelCount = outputChannels;
    destination.channelInterpretation = "speakers";
    const direct = context.createGain();
    direct.channelCount = outputChannels;
    direct.channelCountMode = "explicit";
    direct.channelInterpretation = "speakers";
    analyser.disconnect(destination);
    analyser.connect(direct);
    surroundNodes = [direct];
    disconnectOutput = connectSpeakerOutput(context, direct, destination, outputChannels, calibration);
  }
  if (!available) return;
  const sourceChannels = await decodedChannelCount(context, source).catch(() => 0);
  if (sourceChannels < 1 || sourceChannels > 2 || request !== upmixRequest || audio.paused) return;
  routeDirect();
  destination.channelCount = available;
  destination.channelInterpretation = "discrete";
  const mixChannels = useStore.getState().settings?.aster?.musicMixChannels === 6 ? 6 : available;
  const mixed = stereoSurround(context, analyser, mixChannels);
  analyser.disconnect(destination);
  surroundNodes = mixed.nodes;
  disconnectOutput = connectSpeakerOutput(context, mixed.output, destination, available, calibration);
}

const refreshUpmix = () => { void applyMusicUpmix().catch(() => {}); };
audio.addEventListener("playing", refreshUpmix);
audio.addEventListener("playing", () => {
  if (getMusicEqualizer().enabled) void startMusicAnalysis().catch(() => {});
});
window.addEventListener(AUDIO_ENDPOINT_CHANGE, refreshUpmix);
navigator.mediaDevices?.addEventListener("devicechange", refreshUpmix);
useMusic.subscribe((state, previous) => {
  if (state.shuffle === previous.shuffle) return;
  if (state.shuffle) trackHistory = trackHistory.slice(0, historyPosition + 1);
  shuffleSequence = state.shuffle ? createShuffleSequence(state.queue.length).filter((index) => index !== state.index) : [];
});
useStore.subscribe((state, previous) => {
  if (state.settings?.aster?.musicAppMix !== previous.settings?.aster?.musicAppMix ||
      state.settings?.aster?.musicMixChannels !== previous.settings?.aster?.musicMixChannels) refreshUpmix();
  if (state.settings?.aster?.musicEqualizer === previous.settings?.aster?.musicEqualizer) return;
  const preference = getMusicEqualizer();
  if (updateEqualizer) updateEqualizer(preference);
  else if (preference.enabled && !audio.paused) void startMusicAnalysis().catch(() => {});
});

export async function startMusicAnalysis() {
  audioContext ??= new AudioContext();
  if (audioContext.state !== "running") await audioContext.resume();
  if (audioContext.state !== "running") return;
  const equalizer = getMusicEqualizer();
  if (analyser && mediaSource) {
    if (equalizer.enabled && !updateEqualizer) {
      mediaSource.disconnect(analyser);
      updateEqualizer = connectMusicEqualizer(audioContext, mediaSource, analyser, { ...equalizer, enabled: false });
      updateEqualizer(equalizer);
    }
    return;
  }
  const next = audioContext.createAnalyser();
  next.fftSize = 1024;
  next.smoothingTimeConstant = .75;
  mediaSource = audioContext.createMediaElementSource(audio);
  if (equalizer.enabled) updateEqualizer = connectMusicEqualizer(audioContext, mediaSource, next, equalizer);
  else mediaSource.connect(next);
  next.connect(audioContext.destination);
  analyser = next;
  frequencyBins = new Uint8Array(next.frequencyBinCount);
}

export function readMusicLevels() {
  const levels = { energy: 0, bass: 0, mid: 0, treble: 0 };
  if (!analyser || !audioContext || audio.paused) return levels;
  analyser.getByteFrequencyData(frequencyBins);
  const binHz = audioContext.sampleRate / analyser.fftSize;
  const band = (low: number, high: number) => {
    const first = Math.max(1, Math.ceil(low / binHz));
    const last = Math.min(frequencyBins.length, Math.ceil(high / binHz));
    let squares = 0;
    let peak = 0;
    for (let i = first; i < last; i++) {
      const sample = frequencyBins[i] / 255;
      squares += sample * sample;
      peak = Math.max(peak, sample);
    }
    return .56 * peak + .44 * Math.sqrt(squares / Math.max(1, last - first));
  };
  levels.bass = band(30, 250);
  levels.mid = band(250, 2800);
  levels.treble = band(2800, 10000);
  levels.energy = Math.max(.64 * Math.max(levels.bass, levels.mid, levels.treble),
    levels.bass * .42 + levels.mid * .4 + levels.treble * .18);
  return levels;
}

export function setMusicVolume(volume: number) {
  if (!Number.isFinite(volume)) return;
  volume = Math.max(0, Math.min(100, volume));
  try { localStorage.setItem("aster.localMusicVolume", String(volume)); } catch {}
  audio.volume = volume / 100;
  useMusic.setState({ volume });
}
