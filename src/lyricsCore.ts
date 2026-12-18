// Pure lyrics logic: LRC parsing, the line shown at a playback time and the
// interpolated clock for providers that report their position by polling.
// Nothing here touches the DOM, storage or the network, so it can be tested alone.

export type LyricLine = {
  /** Start time in seconds; `-1` for unsynced text. */
  time: number;
  text: string;
  /** A gap in the vocals, shown as a note. */
  instrumental: boolean;
};

export type ParsedLyrics = { synced: boolean; lines: LyricLine[] };

const TAG = /^\[([^\]]*)\]/;
const TIMESTAMP = /^\s*(\d{1,3})\s*:\s*(\d{1,2})(?:\s*[.:,]\s*(\d{1,3}))?\s*$/;
const WORD_TIMING = /<\d{1,3}:\d{1,2}(?:[.:,]\d{1,3})?>/g;
/** A first line later than this gets an instrumental intro before it. */
export const INTRO_GAP = 4;

/** Seconds from an LRC timestamp body such as `01:02.5`, `1:02.50` or `01:02.500`. */
export function parseTimestamp(value: string): number | null {
  const match = TIMESTAMP.exec(value);
  if (!match) return null;
  const minutes = Number(match[1]);
  const seconds = Number(match[2]);
  if (seconds >= 60) return null;
  const fraction = match[3] ? Number(match[3]) / 10 ** match[3].length : 0;
  return minutes * 60 + seconds + fraction;
}

function cleanText(text: string) {
  return text.replace(WORD_TIMING, "").replace(/\s+/g, " ").trim();
}

/**
 * Parses LRC text. Several timestamps on one line repeat the line, `[offset:±ms]`
 * shifts every line (positive shows lyrics sooner), other tags are metadata and
 * dropped, and empty timed lines become instrumental gaps. Text without any
 * timestamps is returned unsynced.
 */
export function parseLrc(source: string): ParsedLyrics {
  const timed: { time: number; text: string; order: number }[] = [];
  const plain: string[] = [];
  let offset = 0;
  let order = 0;
  for (const raw of source.replace(/^\uFEFF/, "").split(/\r\n|\r|\n/)) {
    let rest = raw.trim();
    const times: number[] = [];
    let tagged = false;
    for (let match = TAG.exec(rest); match; match = TAG.exec(rest)) {
      tagged = true;
      const time = parseTimestamp(match[1]);
      if (time !== null) times.push(time);
      else {
        const meta = /^\s*offset\s*:\s*([+-]?\d+(?:\.\d+)?)\s*$/i.exec(match[1]);
        if (meta) offset = Number(meta[1]) / 1000;
      }
      rest = rest.slice(match[0].length).trimStart();
    }
    const text = cleanText(rest);
    if (times.length) for (const time of times) timed.push({ time, text, order: order++ });
    else if (!tagged || text) plain.push(text);
  }
  if (!timed.length) {
    const lines = plain.join("\n").trim().split("\n").map((text) => text.trim());
    if (lines.length === 1 && !lines[0]) return { synced: false, lines: [] };
    return { synced: false, lines: lines.map((text) => ({ time: -1, text, instrumental: !text })) };
  }
  timed.sort((a, b) => a.time - b.time || a.order - b.order);
  const lines: LyricLine[] = [];
  for (const entry of timed) {
    const time = Math.max(0, entry.time - offset);
    const instrumental = !entry.text;
    const previous = lines[lines.length - 1];
    // Collapse consecutive gaps; a gap at the very end only marks the outro.
    if (instrumental && previous?.instrumental) continue;
    lines.push({ time, text: entry.text, instrumental });
  }
  if (lines.length && !lines[0].instrumental && lines[0].time >= INTRO_GAP) {
    lines.unshift({ time: 0, text: "", instrumental: true });
  }
  if (lines.every((line) => line.instrumental)) return { synced: true, lines: [] };
  return { synced: true, lines };
}

/** Index of the line being sung at `time`, or -1 before the first line. */
export function lineAtTime(lines: readonly LyricLine[], time: number): number {
  if (!lines.length || !Number.isFinite(time) || lines[0].time < 0) return -1;
  let low = 0;
  let high = lines.length - 1;
  let found = -1;
  while (low <= high) {
    const middle = (low + high) >> 1;
    if (lines[middle].time <= time) { found = middle; low = middle + 1; }
    else high = middle - 1;
  }
  return found;
}

/** Progress (0–1) through the line at `index`, used for the instrumental pulse. */
export function lineProgress(lines: readonly LyricLine[], index: number, time: number, duration = 0): number {
  const line = lines[index];
  if (!line || line.time < 0) return 0;
  const end = lines[index + 1]?.time ?? (duration > line.time ? duration : line.time + 5);
  return Math.max(0, Math.min(1, (time - line.time) / Math.max(.001, end - line.time)));
}

export type PlaybackSample = { key: string; position: number; playing: boolean; duration?: number };
export type PlaybackClock = {
  key: string;
  /** Position in seconds at `at`. */
  anchor: number;
  /** `performance.now()` milliseconds of the anchor. */
  at: number;
  playing: boolean;
  duration: number;
  /** The last raw position the provider reported, to recognise repeated polls. */
  sample: number;
};

/** Jumps larger than this are seeks, not drift. */
export const SEEK_THRESHOLD = 1.5;

export function readClock(clock: PlaybackClock | undefined, now: number): number {
  if (!clock) return 0;
  const position = clock.playing ? clock.anchor + Math.max(0, now - clock.at) / 1000 : clock.anchor;
  return clock.duration > 0 ? Math.min(position, clock.duration) : position;
}

/**
 * Folds one polled sample into the clock. Providers report positions that are
 * already slightly old, so between polls the clock runs on its own and only
 * moves forward to a newer sample; a repeated sample is ignored, a large jump
 * (seek), a new track or a play/pause change snaps to the sample.
 */
export function syncClock(clock: PlaybackClock | undefined, sample: PlaybackSample, now: number): PlaybackClock {
  const position = Number.isFinite(sample.position) ? Math.max(0, sample.position) : 0;
  const duration = sample.duration && Number.isFinite(sample.duration) ? sample.duration : 0;
  const snap = (): PlaybackClock => ({ key: sample.key, anchor: position, at: now, playing: sample.playing, duration, sample: position });
  if (!clock || clock.key !== sample.key || clock.playing !== sample.playing) return snap();
  if (position === clock.sample) return clock.duration === duration ? clock : { ...clock, duration };
  const predicted = readClock(clock, now);
  const difference = position - predicted;
  if (Math.abs(difference) > SEEK_THRESHOLD || !sample.playing) return snap();
  if (difference > 0) return { ...clock, anchor: position, at: now, duration, sample: position };
  return { ...clock, duration, sample: position };
}

/** Removes decorations streaming services add to titles, for a looser search. */
export function searchTitle(title: string): string {
  return title
    .replace(/\s*[([](?:feat\.?|ft\.?|with|con|prod\.?)[^)\]]*[)\]]/gi, "")
    .replace(/\s+-\s+(?:\d{4}\s+)?(?:remaster(?:ed)?|live|radio edit|single version|mono|stereo|acoustic|version|edit)\b.*$/i, "")
    .replace(/\s+/g, " ")
    .trim();
}

/** First credited artist, for services that list several in one string. */
export function primaryArtist(artist: string): string {
  return artist.split(/\s*(?:[,;&]|\s(?:feat\.?|ft\.?)\s)\s*/i)[0]?.trim() || artist.trim();
}

const fold = (value: string) => value.normalize("NFKD").replace(/[̀-ͯ]/g, "").toLowerCase()
  .replace(/[^\p{L}\p{N}]+/gu, " ").trim();

export type LyricsCandidate = {
  trackName?: string; artistName?: string; albumName?: string; duration?: number;
  instrumental?: boolean; syncedLyrics?: string | null; plainLyrics?: string | null;
};

/** Picks the search result closest to the track, preferring synced lyrics. */
export function bestCandidate<T extends LyricsCandidate>(results: readonly T[], track: { title: string; artist: string; duration?: number }): T | undefined {
  const title = fold(searchTitle(track.title));
  const artist = fold(primaryArtist(track.artist));
  let best: T | undefined;
  let bestScore = -Infinity;
  for (const result of results) {
    if (!result.syncedLyrics?.trim() && !result.plainLyrics?.trim()) continue;
    const name = fold(searchTitle(result.trackName ?? ""));
    const by = fold(result.artistName ?? "");
    if (!name || (name !== title && !name.includes(title) && !title.includes(name))) continue;
    if (artist && by && !by.includes(artist) && !artist.includes(by)) continue;
    const gap = track.duration && result.duration ? Math.abs(track.duration - result.duration) : 0;
    if (gap > 8) continue;
    const score = (result.syncedLyrics?.trim() ? 10 : 0) + (name === title ? 4 : 0) + (by === artist ? 2 : 0) - gap;
    if (score > bestScore) { best = result; bestScore = score; }
  }
  return best;
}
