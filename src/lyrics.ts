// Finds lyrics for the playing track: a sidecar .lrc next to a local file first,
// then LRCLIB. Answers are cached in memory and in a small localStorage LRU so a
// track asks the service once, and a failing service only leaves the calm
// "not available" state behind.
import { useEffect, useState } from "react";
import { isTauri } from "./api";
import { invoke, publicJson } from "./asterApi";
import { bestCandidate, parseLrc, primaryArtist, searchTitle, type LyricLine, type LyricsCandidate } from "./lyricsCore";

export type LyricsTrack = { title: string; artist: string; album?: string; duration?: number; path?: string };
export type LyricsSource = "file" | "lrclib";
export type Lyrics =
  | { state: "loading" }
  | { state: "none" }
  | { state: "ready"; synced: boolean; lines: LyricLine[]; source: LyricsSource };

type Stored = { text: string; synced: boolean; source: LyricsSource } | null;
type Entry = { value: Stored; at: number };

const STORAGE_KEY = "aster.lyrics.cache.v1";
const STORAGE_LIMIT = 40;
const MAX_TEXT = 48_000;
const FOUND_TTL = 30 * 24 * 3600_000;
const MISSING_TTL = 24 * 3600_000;
const RETRY_AFTER = 2 * 60_000;
const LRCLIB = "https://lrclib.net/api";

const memory = new Map<string, Entry>();
const pending = new Map<string, Promise<Stored>>();
const failures = new Map<string, number>();

export function lyricsKey(track: LyricsTrack) {
  const meta = [track.artist, track.title, track.album ?? ""]
    .map((part) => String(part).trim().toLowerCase()).join("␟");
  return track.path ? `file:${track.path}␟${meta}` : `meta:${meta}`;
}

function readStorage(): Record<string, Entry> {
  try {
    const value = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    return value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, Entry> : {};
  } catch { return {}; }
}

function fresh(entry: Entry | undefined, now = Date.now()): entry is Entry {
  return !!entry && typeof entry.at === "number" && now - entry.at < (entry.value ? FOUND_TTL : MISSING_TTL);
}

function remember(key: string, value: Stored) {
  const entry = { value, at: Date.now() };
  memory.delete(key);
  memory.set(key, entry);
  while (memory.size > STORAGE_LIMIT * 2) memory.delete(memory.keys().next().value!);
  try {
    const stored = readStorage();
    delete stored[key];
    stored[key] = entry;
    const keys = Object.keys(stored);
    for (const old of keys.slice(0, Math.max(0, keys.length - STORAGE_LIMIT))) delete stored[old];
    localStorage.setItem(STORAGE_KEY, JSON.stringify(stored));
  } catch {
    // Storage full or unavailable: the memory cache still prevents repeat requests.
  }
}

export function cachedLyrics(key: string): Stored | undefined {
  const known = memory.get(key);
  if (fresh(known)) return known.value;
  const stored = readStorage()[key];
  if (!fresh(stored)) return undefined;
  memory.set(key, stored);
  return stored.value;
}

const sidecarLyrics = (path: string) => isTauri
  ? invoke<string | null>("music_lyrics", { path }).catch(() => null)
  : Promise.resolve(null);

type LrclibRecord = LyricsCandidate & { id?: number };

function query(params: Record<string, string | number | undefined>) {
  const search = new URLSearchParams();
  for (const [name, value] of Object.entries(params)) {
    if (value !== undefined && String(value).trim()) search.set(name, String(value).trim());
  }
  return search.toString();
}

function fromRecord(record: LrclibRecord | undefined | null): Stored {
  if (!record || record.instrumental) return null;
  const synced = record.syncedLyrics?.trim();
  if (synced && parseLrc(synced).synced) return { text: synced.slice(0, MAX_TEXT), synced: true, source: "lrclib" };
  const plain = record.plainLyrics?.trim();
  return plain ? { text: plain.slice(0, MAX_TEXT), synced: false, source: "lrclib" } : null;
}

async function lrclibLyrics(track: LyricsTrack): Promise<Stored> {
  const duration = track.duration && track.duration >= 1 && track.duration <= 3600 ? Math.round(track.duration) : undefined;
  let exact: Stored = null;
  try {
    exact = fromRecord(await publicJson<LrclibRecord>(`${LRCLIB}/get?${query({
      artist_name: track.artist, track_name: track.title, album_name: track.album, duration,
    })}`));
  } catch {
    // A 404 and a transient error look the same here; the search below decides.
  }
  if (exact?.synced) return exact;
  // Search is the authority on "not found": an empty array is a real answer,
  // while a thrown request is a failure that must not be cached as missing.
  const results = await publicJson<LrclibRecord[]>(`${LRCLIB}/search?${query({
    track_name: searchTitle(track.title) || track.title, artist_name: primaryArtist(track.artist),
  })}`);
  const found = fromRecord(bestCandidate(Array.isArray(results) ? results : [], { ...track, duration }));
  return found?.synced ? found : exact ?? found;
}

async function resolve(track: LyricsTrack): Promise<Stored> {
  if (track.path) {
    const text = (await sidecarLyrics(track.path))?.trim();
    if (text) {
      const parsed = parseLrc(text);
      if (parsed.lines.length) return { text: text.slice(0, MAX_TEXT), synced: parsed.synced, source: "file" };
    }
  }
  if (!track.title.trim() || !track.artist.trim()) return null;
  return lrclibLyrics(track);
}

/** Lyrics text for a track, from cache when possible. Rejects only on transient failures. */
export function loadLyrics(track: LyricsTrack): Promise<Stored> {
  const key = lyricsKey(track);
  const known = cachedLyrics(key);
  if (known !== undefined) return Promise.resolve(known);
  const running = pending.get(key);
  if (running) return running;
  const failed = failures.get(key);
  if (failed && Date.now() - failed < RETRY_AFTER) return Promise.reject(new Error("Lyrics recently failed"));
  const request = resolve(track).then((value) => {
    failures.delete(key);
    remember(key, value);
    return value;
  }, (error) => {
    failures.set(key, Date.now());
    throw error;
  }).finally(() => pending.delete(key));
  pending.set(key, request);
  return request;
}

function toLyrics(value: Stored): Lyrics {
  if (!value) return { state: "none" };
  const parsed = parseLrc(value.text);
  if (!parsed.lines.length) return { state: "none" };
  return { state: "ready", synced: parsed.synced, lines: parsed.lines, source: value.source };
}

/** Loads lyrics in the background while `enabled`; the UI never waits on it. */
export function useLyrics(track: LyricsTrack | undefined, enabled = true): Lyrics {
  const key = track?.title ? lyricsKey(track) : "";
  const [result, setResult] = useState<{ key: string; lyrics: Lyrics }>();
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (!enabled || !track || !key) return;
    const known = cachedLyrics(key);
    if (known !== undefined) {
      setResult((previous) => previous?.key === key && previous.lyrics.state !== "loading" ? previous : { key, lyrics: toLyrics(known) });
      return;
    }
    let current = true;
    let retry = 0;
    // Let quick skips settle before asking the service.
    const timer = window.setTimeout(() => {
      void loadLyrics(track).then((value) => { if (current) setResult({ key, lyrics: toLyrics(value) }); },
        () => {
          if (!current) return;
          setResult({ key, lyrics: { state: "none" } });
          retry = window.setTimeout(() => setAttempt((value) => value + 1), RETRY_AFTER + 1000);
        });
    }, 350);
    return () => { current = false; window.clearTimeout(timer); window.clearTimeout(retry); };
    // The key captures every field of the track that matters.
  }, [key, enabled, attempt]);
  if (!key) return { state: "none" };
  return result?.key === key ? result.lyrics : { state: "loading" };
}
