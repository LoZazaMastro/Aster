/**
 * Andrea, 22 Dec: the mascot keeps time with the music, as the cat of spicetify-cat-jam-synced does. That
 * one is given the beats by Spotify; Aster finds them in the music it is playing: the rises of the low end
 * are kept for a few seconds, the interval at which they repeat is the tempo, and where they fall is the beat.
 * A tempo written in the file's tags is trusted for the speed, and only the place of the beat is listened for.
 */
import { useEffect, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { api, isTauri, toSrc } from "./api";
import { localMusicPosition, readMusicLevels, startMusicAnalysis } from "./music";
import { externalMediaApp } from "./userMusicPlayback";

/** A beat: the tempo, and a moment (on performance.now()'s clock) at which one fell. */
export type MusicBeat = { bpm: number; at: number };

const HOP = 20;
const KEPT = 400;
const SLOWEST = 62;
const FASTEST = 190;
const rises = new Float32Array(KEPT);
let head = 0;
let filled = 0;
let level = 0;
let clock = 0;
let sinceEstimate = 0;
let hint: number | null = null;
let found: MusicBeat | null = null;
let timer = 0;
let users = 0;
let reported = false;
// Andrea, 22 Dec: «la mascotte non va a ritmo». The beat was listened for in local music only: with Spotify
// or YouTube Music playing, the levels of that source are read instead, the ones its visualizer already uses.
let local = true;
let provided = { bass: 0, energy: 0 };
let asking = false;
function readProvider() {
  if (asking || !isTauri) return provided;
  const app = externalMediaApp();
  const meter = app === "Spotify Connect" ? "spotifyConnect" : app === "YouTube Music" ? "youtubeMusic" : /spotify/i.test(app) ? "spotifyDesktop" : null;
  if (!meter) { provided = { bass: 0, energy: 0 }; return provided; }
  asking = true;
  void (meter === "spotifyConnect" ? invoke<typeof provided>("spotify_connect_levels") : invoke<typeof provided>("provider_visual_levels", { provider: meter }))
    .then((levels) => { provided = levels ?? { bass: 0, energy: 0 }; }, () => { provided = { bass: 0, energy: 0 }; })
    .finally(() => { asking = false; });
  return provided;
}
// Andrea, 22 Dec: «anche per la musica in locale fa schifo». What is heard while it plays is too coarse to
// place a beat. A song Aster plays from a file is read from the file itself: its rises, a hundred a second,
// are known for the whole song, the ones about to come included, and the beat is placed on the song's own clock.
const STEP = 110;
let curve: Float32Array | null = null;
let curveTrack: string | null = null;
let stepMs = 10;
let wantedTrack: string | null = null;
async function readTrack(path: string) {
  try {
    const response = await fetch(toSrc(path));
    if (!response.ok) return;
    const bytes = await response.arrayBuffer();
    if (bytes.byteLength > 150 * 1024 * 1024 || wantedTrack !== path) return;
    const sound = await new OfflineAudioContext(1, 1, 11025).decodeAudioData(bytes);
    if (wantedTrack !== path) return;
    const channels = Array.from({ length: sound.numberOfChannels }, (_, index) => sound.getChannelData(index));
    const count = Math.floor(sound.length / STEP);
    const found = new Float32Array(count);
    // The low end, where the beat is, weighs most: a filter that lets through what is under about 150 Hz.
    const keep = 1 - Math.exp(-2 * Math.PI * 150 / sound.sampleRate);
    let low = 0, before = 0;
    for (let i = 0; i < count; i++) {
      let deep = 0, all = 0;
      for (let at = i * STEP; at < (i + 1) * STEP; at++) {
        let value = 0;
        for (const channel of channels) value += channel[at];
        value /= channels.length || 1;
        low += keep * (value - low);
        deep += low * low;
        all += value * value;
      }
      const heard = Math.sqrt(deep / STEP) * .7 + Math.sqrt(all / STEP) * .3;
      found[i] = Math.max(0, heard - before);
      before = heard;
    }
    stepMs = STEP / sound.sampleRate * 1000;
    curve = found;
    curveTrack = path;
    sinceEstimate = 1000;
  } catch { /* The song is followed by ear, as before. */ }
}
// Spotify playing through Aster: the beats come from Spotify's own analysis of the track, as its apps get
// them, and are placed on the track's clock. Nothing is listened for unless Spotify gives none.
let spotifyUri: string | null = null;
let spotifyBeats: number[] | null = null;
let spotifyRead: { position: number; at: number } | null = null;
let spotifyAsking = false;
let spotifyTick = 0;
function askSpotify() {
  if (spotifyAsking || spotifyTick++ % 50) return;
  spotifyAsking = true;
  const asked = performance.now();
  void invoke<{ uri: string; position: number; beats?: number[] | null } | null>("spotify_connect_beats", { known: spotifyUri }).then((now) => {
    if (!now) { spotifyRead = null; return; }
    if (now.beats) {
      if (now.uri !== spotifyUri) api.log("info", `music: ${now.beats.length} beats of the track given by Spotify`);
      spotifyUri = now.uri;
      spotifyBeats = now.beats;
    } else if (now.uri !== spotifyUri) { spotifyUri = null; spotifyBeats = null; }
    spotifyRead = { position: now.position, at: (asked + performance.now()) / 2 };
  }, () => { spotifyRead = null; }).finally(() => { spotifyAsking = false; });
}
/** True when the beat was placed from Spotify's own. */
function spotifyBeat() {
  const beats = spotifyBeats, read = spotifyRead, now = performance.now();
  if (!beats || beats.length < 8 || !read || now - read.at > 5000) return false;
  if (++sinceEstimate < 25) return true;
  sinceEstimate = 0;
  const position = read.position + (now - read.at) / 1000;
  let low = 0, high = beats.length - 1;
  while (low < high) { const middle = (low + high) >> 1; if (beats[middle] < position) low = middle + 1; else high = middle; }
  const first = Math.max(0, low - 4), last = Math.min(beats.length - 1, low + 4);
  if (last - first < 2 || beats[last] <= beats[first]) return false;
  publish({ bpm: 60 * (last - first) / (beats[last] - beats[first]), at: now + (beats[low] - position) * 1000 });
  return true;
}
const listeners = new Set<() => void>();

function publish(next: MusicBeat | null) {
  if (next === found) return;
  found = next;
  listeners.forEach((listener) => listener());
}

function forget() {
  head = 0; filled = 0; level = 0; clock = 0; sinceEstimate = 0;
  reported = false;
  publish(null);
}

/** The tempo of the tags brought into the range people tap along to. */
function tapped(bpm: number) {
  let tempo = bpm;
  while (tempo < SLOWEST) tempo *= 2;
  while (tempo > FASTEST) tempo /= 2;
  return tempo;
}

/** The tempo and the last beat in a curve of rises, one value every `hop` milliseconds, the newest last. */
export function beatIn(curve: Float32Array, hop: number, known?: number | null, previous?: number | null): { bpm: number; back: number } | null {
  const count = curve.length;
  let mean = 0;
  for (let i = 0; i < count; i++) mean += curve[i];
  mean /= count || 1;
  const flat = new Float32Array(count);
  let power = 0;
  // A beat rarely falls on a reading: each rise is shared with its neighbours, so a tempo that does not
  // divide the readings evenly counts as much as one that does.
  for (let i = 0; i < count; i++) {
    flat[i] = .5 * curve[i] + .25 * (curve[i - 1] ?? curve[i]) + .25 * (curve[i + 1] ?? curve[i]) - mean;
    power += flat[i] * flat[i];
  }
  if (power / (count || 1) < 1e-6) return null;
  const repeat = (lag: number) => {
    if (lag >= count) return 0;
    let sum = 0;
    for (let i = lag; i < count; i++) sum += flat[i] * flat[i - lag];
    return sum / (count - lag);
  };
  let period: number;
  if (known) period = 60000 / tapped(known) / hop;
  else {
    const first = Math.round(60000 / FASTEST / hop), last = Math.min(Math.round(60000 / SLOWEST / hop), Math.floor(count / 5));
    const repeats = new Map<number, number>();
    const again = (lag: number) => {
      const whole = Math.round(lag);
      let value = repeats.get(whole);
      if (value === undefined) repeats.set(whole, value = repeat(whole));
      return value;
    };
    let best = 0, bestScore = 0;
    // Tried a quarter of a reading at a time: a tempo is seldom a whole number of readings.
    for (let lag = first; lag <= last; lag += .25) {
      const bpm = 60000 / (lag * hop);
      // The same pulse is heard at half and at double the speed: the one closest to a walking pace wins.
      const pace = Math.exp(-.5 * (Math.log2(bpm / 120) / .7) ** 2);
      // A pulse comes back after two, three and four of its intervals as well: one and a half of them, where
      // the beat meets the off-beat, does not.
      const score = (again(lag) + again(lag * 2) + again(lag * 3) + again(lag * 4)) / 4 * pace;
      if (score > bestScore) { bestScore = score; best = lag; }
    }
    if (!best || again(best) < .1 * power / count) return null;
    period = best;
    // A tempo already followed is not swapped for its half or its double by one phrase of the song.
    if (previous) {
      const ratio = 60000 / (period * hop) / previous;
      if (Math.abs(ratio - 2) < .12) period *= 2;
      else if (Math.abs(ratio - .5) < .06) period /= 2;
    }
  }
  // Where the beat falls: the place in the period that gathers the most rises.
  let back = 0, most = -Infinity;
  for (let shift = 0; shift < Math.ceil(period); shift++) {
    let sum = 0;
    for (let at = count - 1 - shift; at >= 0; at -= period) {
      const index = Math.round(at);
      sum += flat[index] + .5 * ((flat[index - 1] ?? 0) + (flat[index + 1] ?? 0));
    }
    if (sum > most) { most = sum; back = shift; }
  }
  return { bpm: 60000 / (period * hop), back: back * hop };
}

function listen() {
  if (document.hidden) { clock = 0; return; }
  if (local && curve && curveTrack === wantedTrack) {
    if (++sinceEstimate < 25) return;
    sinceEstimate = 0;
    const position = localMusicPosition() * 1000;
    // Ten seconds already played and four still to come.
    const end = Math.min(curve.length, Math.round(position / stepMs) + 400);
    const start = Math.max(0, end - 1400);
    if (end - start < 500) return;
    const beat = beatIn(curve.subarray(start, end), stepMs, hint, found?.bpm);
    if (!beat) return;
    if (!reported) { reported = true; api.log("info", `music: beat found at ${beat.bpm.toFixed(1)} BPM (tags: ${hint ?? "none"}, read from the song's file)`); }
    publish({ bpm: beat.bpm, at: performance.now() + end * stepMs - beat.back - position });
    return;
  }
  const now = performance.now();
  let steps = clock ? Math.round((now - clock) / HOP) : 1;
  if (steps < 1) return;
  // Too long without a reading (the window was busy): what was kept no longer shares one clock.
  if (steps > 25) { head = 0; filled = 0; steps = 1; clock = 0; }
  if (!local && isTauri && externalMediaApp() === "Spotify Connect") { askSpotify(); if (spotifyBeat()) return; }
  const { bass, energy } = local ? readMusicLevels() : readProvider();
  const heard = bass * .7 + energy * .3;
  const rise = Math.max(0, heard - level);
  level = heard;
  clock = clock ? clock + steps * HOP : now;
  while (steps-- > 0) {
    rises[head] = steps ? 0 : rise;
    head = (head + 1) % KEPT;
    filled = Math.min(KEPT, filled + 1);
  }
  if (++sinceEstimate < 50 || filled < 200) return;
  sinceEstimate = 0;
  const kept = new Float32Array(filled);
  for (let i = 0; i < filled; i++) kept[i] = rises[(head - filled + i + KEPT * 2) % KEPT];
  const beat = beatIn(kept, HOP, hint, found?.bpm);
  // A passage without a pulse keeps the beat it had: the song has not changed its tempo.
  if (!beat) return;
  // Once for each song: the tempo found, and the one its tags give, to compare them afterwards.
  if (!reported) { reported = true; api.log("info", `music: beat found at ${beat.bpm.toFixed(1)} BPM (tags: ${hint ?? "none"}, heard from ${local ? "local music" : externalMediaApp() || "another source"})`); }
  publish({ bpm: beat.bpm, at: clock - beat.back });
}

/** The beat of the music Aster is playing, or null while there is none to follow. */
export function useMusicBeat(active: boolean, tagged?: number | null, track?: string | null): MusicBeat | null {
  useEffect(() => { if (active) { hint = tagged && tagged >= 30 && tagged <= 300 ? tagged : null; } }, [active, tagged]);
  // Another song: nothing heard so far says where its beat is.
  useEffect(() => { if (active) forget(); }, [active, track]);
  useEffect(() => {
    if (!active) return;
    local = track != null;
    wantedTrack = track ?? null;
    if (track && track !== curveTrack) { curve = null; curveTrack = null; void readTrack(track); }
    if (local) void startMusicAnalysis().catch(() => {});
  }, [active, track]);
  useEffect(() => {
    if (!active) return;
    if (users++ === 0) {
      timer = window.setInterval(listen, HOP);
    }
    return () => {
      if (--users > 0) return;
      window.clearInterval(timer);
      forget();
    };
  }, [active]);
  const beat = useSyncExternalStore((listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; }, () => found);
  return active ? beat : null;
}
