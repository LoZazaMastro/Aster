import { invoke } from "@tauri-apps/api/core";
import { isTauri, toSrc } from "./api";
import { gameBusy, waitForGameIdle } from "./gameIdle";

/**
 * Local game art, small and ready.
 *
 * Covers and backgrounds on disk are 1200×1800 covers and 3840 px backgrounds of 1–5 MB each. The
 * page asks the `aster-thumb` protocol (src-tauri/src/art_thumbs.rs) for a copy scaled to what the
 * screen shows: a cover tile of ~350 px gets a 512 px picture of ~30 KB instead of 1 MB, and the
 * Home's background the width of the screen. Those copies are made off the UI thread and kept on disk.
 *
 * On top of that, a small queue with priorities decodes pictures before they are needed (the rows
 * after the visible ones, the games next to the selected one) and remembers which are ready, so a
 * tile that comes back into view, or a background that is selected again, shows at once.
 */

type Internals = { convertFileSrc?: (path: string, protocol?: string) => string };
const internals = () => (window as unknown as { __TAURI_INTERNALS__?: Internals }).__TAURI_INTERNALS__;

/** A picture on this computer (a Windows drive or share), not a web address. */
export function isLocalArt(path: string) {
  return /^(?:[a-z]:[\\/]|\\\\)/i.test(path);
}

const roundUp = (value: number, step = 64) => Math.ceil(value / step) * step;
const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));
const screenPixels = () => ({
  width: Math.max(screen.width, innerWidth) * devicePixelRatio,
  height: Math.max(screen.height, innerHeight) * devicePixelRatio,
});

/**
 * The long edge of a Library tile, measured by the grid itself (Library.tsx) and remembered for the
 * next start, when the copies are made and the first screen decoded before the Library is opened.
 */
const TILE_EDGE_KEY = "aster.libraryTileEdge";
/** A grid tile grows by this when focused (`.grid .cover.is-focused` in styles.css). */
const TILE_FOCUS_SCALE = 1.06;
/** PC Library and Emulation each remember their own size: sharing one, every switch of tab made the other
 *  grid's copies the wrong size, and the emulated covers were decoded again from scratch each visit. */
export type TileGrid = "library" | "emulation";
const tileEdges: Record<TileGrid, number> = { library: 0, emulation: 0 };
const edgeKey = (grid: TileGrid) => grid === "library" ? TILE_EDGE_KEY : `${TILE_EDGE_KEY}.${grid}`;
for (const grid of ["library", "emulation"] as const) {
  try {
    const stored = Number(localStorage.getItem(edgeKey(grid)));
    if (Number.isFinite(stored) && stored >= 128 && stored <= 1024 && stored % 64 === 0) tileEdges[grid] = stored;
  } catch { /* storage unavailable */ }
}

/**
 * The Library's tile is this tall, in CSS pixels: its pictures are asked no larger than it shows
 * them (a 4K grid of seven columns shows 485 px, not the 1024 px a Home card needs: a quarter of
 * the pixels to read, decode and keep). Returns the edge to ask for.
 */
export function measuredTileEdge(cssPixels: number, grid: TileGrid = "library") {
  if (!(cssPixels > 0)) return tileEdges[grid];
  const edge = Math.min(artEdge.cover(), roundUp(Math.max(128, cssPixels * devicePixelRatio * TILE_FOCUS_SCALE)));
  if (edge !== tileEdges[grid]) {
    tileEdges[grid] = edge;
    try { localStorage.setItem(edgeKey(grid), String(edge)); } catch { /* storage unavailable */ }
  }
  return edge;
}

/** Long edge, in pixels, of the pictures asked for each use. Multiples of 64, like the Rust side. */
export const artEdge = {
  /** A cover tile, focused and scaled up included (Home's focused card is ~38% of the screen's height). */
  cover: () => roundUp(clamp(screenPixels().height * .45, 320, 1024)),
  /** A Library tile, once its grid has been measured (now or on an earlier run); 0 before that. */
  tile: () => tileEdges.library,
  /** A cover shown large (details page, workspace). */
  large: () => roundUp(clamp(screenPixels().height, 768, 2048)),
  /** The Home's background: the screen's width. */
  hero: () => roundUp(clamp(screenPixels().width, 960, 3840)),
  /** A portrait cover stretched and blurred as a background: detail is lost anyway. */
  soft: () => 512,
  /** Enough to read the dominant colour. */
  accent: () => 64,
};

/** Andrea, 11 Dec: a picture chosen from a catalog (LaunchBox, SteamGridDB…) can be 6096×8579; through `aster-thumb`
 *  it is fetched once, kept on disk and served at the size asked for. Steam's and Microsoft's own images come sized
 *  already (and fill the store tabs by the hundred): they stay direct. */
const SIZED_HOSTS = /(?:^|\.)(?:steamstatic\.com|steampowered\.com|steamusercontent\.com|s-microsoft\.com|xboxlive\.com|microsoft\.com)$/i;
export function isRemoteArt(path: string) {
  if (!/^https?:\/\//i.test(path) || !URL.canParse(path)) return false;
  return !SIZED_HOSTS.test(new URL(path).hostname);
}

/** A picture `thumbSrc` can scale: a local file, or a web picture from a catalog. */
export const isScalableArt = (path: string) => isLocalArt(path) || isRemoteArt(path);

/** The address of `path` scaled to `edge`; the original (asset protocol or web address) otherwise. */
export function thumbSrc(path: string, edge: number, storePortrait = false) {
  const convert = internals()?.convertFileSrc;
  if (!convert || !edge) return toSrc(path);
  const size = storePortrait ? "900&portrait=1" : roundUp(edge);
  if (isRemoteArt(path)) return `${convert("", "aster-thumb").replace(/\/?$/, "/")}remote?url=${encodeURIComponent(path)}&max=${size}`;
  if (!isLocalArt(path)) return toSrc(path);
  return `${convert(path, "aster-thumb")}?max=${size}`;
}

export function isThumbSrc(src: string) {
  return /^(?:aster-thumb:|https?:\/\/aster-thumb\.localhost\/)/i.test(src);
}

// ---- Decoding queue -------------------------------------------------------------------------

export const enum Priority { preload = 0, near = 1, now = 2 }

interface Entry {
  url: string;
  priority: Priority;
  state: "queued" | "loading" | "ready" | "failed";
  promise: Promise<HTMLImageElement | null>;
  resolve: (image: HTMLImageElement | null) => void;
  image?: HTMLImageElement;
  bytes: number;
  wanted: number;
  /** Who asked for it ahead of time (see cancelPreloads): the Library's rows, or nothing for the Home's backgrounds. */
  group?: string;
}

const PARALLEL = 6;
/**
 * Pictures being made by art_thumbs.rs at once (its PARALLEL_DECODES). Preloads only start while
 * fewer than this are on their way, the tiles on screen included: what is visible is never queued
 * behind rows that haven't scrolled in yet.
 */
const BACKGROUND_SLOTS = 3;
/**
 * Decoded pixels kept referenced (width × height × 4). Older ones are let go first. Enough for a
 * library of ~300 tiles at their own size (512 px: 1 MB each) plus the Home's backgrounds: at 160 MB
 * with 1024 px tiles it held 38 covers, fewer than the grid mounts and preloads at once, so rows
 * were let go before they scrolled in and every row scrolled back to was fetched again.
 */
// 192 MB: about 190 covers at the 512 px a 4K tile asks for, three screens of the grid and the rows
// around them. More than that only adds to Aster's memory, which was about 4 GB in use with 384 MB here.
const BUDGET = 192 * 1024 * 1024;
/**
 * How many pictures of this long edge are worth decoding ahead of time: what stays well inside the
 * budget, so that the ones nearest to the screen (decoded first) aren't the first to be let go.
 */
export const preloadCapacity = (edge: number) => edge > 0 ? Math.floor(BUDGET * .6 / (edge * edge * 4)) : 0;
const entries = new Map<string, Entry>();
let loading = 0;
/** <img> elements on screen whose local picture is still on its way (Img.tsx). */
let onscreen = 0;
let held = 0;
let stamp = 0;

function touch(entry: Entry) {
  entries.delete(entry.url);
  entries.set(entry.url, entry);
}

function evict() {
  for (const entry of entries.values()) {
    if (held <= BUDGET) break;
    if (entry.state !== "ready" && entry.state !== "failed") continue;
    entries.delete(entry.url);
    held -= entry.bytes;
  }
}

function pump() {
  while (loading < PARALLEL) {
    let next: Entry | undefined;
    for (const entry of entries.values()) {
      if (entry.state !== "queued") continue;
      // Highest priority first; within one, the most recently asked for (the latest selection wins).
      if (!next || entry.priority > next.priority || (entry.priority === next.priority && entry.wanted > next.wanted)) next = entry;
    }
    if (!next) return;
    // Ahead-of-time work waits while what the screen shows is still loading.
    if (next.priority < Priority.now && loading + onscreen >= BACKGROUND_SLOTS) return;
    start(next);
  }
}

function start(entry: Entry) {
  entry.state = "loading";
  loading++;
  const image = new Image();
  image.decoding = "async";
  const finish = (ok: boolean) => {
    loading--;
    // Steam answers some missing art with a 1×1 placeholder.
    if (ok && image.naturalWidth >= 8) {
      entry.state = "ready";
      entry.image = image;
      entry.bytes = image.naturalWidth * image.naturalHeight * 4;
      held += entry.bytes;
      entry.resolve(image);
      evict();
    } else {
      entry.state = "failed";
      entry.resolve(null);
    }
    pump();
  };
  image.src = entry.url;
  image.decode().then(() => finish(true), () => finish(image.complete && image.naturalWidth > 0));
}

/** Decodes `url` (once; later calls share the result). Resolves null when it fails. */
export function loadImage(url: string, priority = Priority.now, group?: string): Promise<HTMLImageElement | null> {
  const known = entries.get(url);
  if (known) {
    known.wanted = ++stamp;
    if (group) known.group = group;
    if (priority > known.priority) known.priority = priority;
    touch(known);
    if (known.state === "queued") pump();
    return known.promise;
  }
  let resolve!: Entry["resolve"];
  const promise = new Promise<HTMLImageElement | null>((done) => { resolve = done; });
  const entry: Entry = { url, priority, state: "queued", promise, resolve, bytes: 0, wanted: ++stamp, group };
  entries.set(url, entry);
  pump();
  return promise;
}

/** Decoded and kept: an <img> with this address paints at once. */
export function isDecoded(url: string) {
  return entries.get(url)?.state === "ready";
}

export function decodedImageWidth(url: string) {
  return entries.get(url)?.image?.naturalWidth;
}

export function hasFailed(url: string) {
  return entries.get(url)?.state === "failed";
}

/** Marks an address an <img> just finished loading, so its next mount needs no fade-in wait. */
export function rememberDecoded(url: string, image: HTMLImageElement) {
  const known = entries.get(url);
  if (known?.state === "ready") return touch(known);
  if (known && known.state !== "failed") return;
  const bytes = image.naturalWidth * image.naturalHeight * 4;
  const entry: Entry = { url, priority: Priority.now, state: "ready", promise: Promise.resolve(image), resolve: () => {}, image, bytes, wanted: ++stamp };
  entries.set(url, entry);
  held += bytes;
  evict();
}

/**
 * An <img> on screen has started loading a local picture: preloads hold back until it is in.
 * Returns the call that says it is done (loaded, failed or gone); calling it twice is harmless.
 */
export function trackOnscreen(): () => void {
  onscreen++;
  let done = false;
  const release = () => {
    if (done) return;
    done = true;
    clearTimeout(timeout);
    onscreen--;
    pump();
  };
  // A request that never answers must not hold the preloads back for good.
  const timeout = setTimeout(release, 10_000);
  return release;
}

/** Starts decoding these in the background, after anything asked for with a higher priority. */
export function preloadImages(urls: Iterable<string>, priority = Priority.preload, group?: string) {
  for (const url of urls) if (url) void loadImage(url, priority, group);
}

/** What was wanted now and no longer is (a game run past) waits like a preload, if not started yet. */
export function demote(urls: Iterable<string>) {
  for (const url of urls) {
    const entry = entries.get(url);
    if (entry?.state === "queued") entry.priority = Priority.preload;
  }
}

/**
 * Drops queued preloads (not started yet) that aren't in `keep`: after a long jump, the rows or
 * games passed over are no longer worth decoding. Only those of the same `group`: the Home moving
 * to another game doesn't drop the Library's rows, nor the Library the Home's backgrounds.
 */
export function cancelPreloads(keep: Set<string>, below = Priority.now, group?: string) {
  for (const entry of [...entries.values()]) {
    if (entry.state !== "queued" || entry.priority >= below || entry.group !== group || keep.has(entry.url)) continue;
    entries.delete(entry.url);
    entry.resolve(null);
  }
}

// Previews from before the thumbnails were made in Rust: a WebP copy of every cover in Cache Storage.
setTimeout(() => { void window.caches?.delete("aster.game-cover-previews.v1").catch(() => {}); }, 15_000);

type Thumbnail = { path: string; edge: number };
const THUMBNAIL_BATCH = 4;
const pendingThumbnails = new Map<string, Thumbnail[]>();
const lastPrepared = new Map<string, string>();
let preparing = false;

/** Only speculative copies wait for games. Visible images still have their own priority queue. */
export function prepareThumbnails(items: Thumbnail[], name = "home") {
  if (!isTauri) return;
  // Keep the latest list for each view, including an empty list that supersedes earlier work.
  pendingThumbnails.set(name, items);
  if (preparing) return;
  preparing = true;
  queueMicrotask(() => void drainThumbnails());
}

async function drainThumbnails() {
  // The native worker accepts one request at a time. Leave at most one small batch in flight at launch.
  const sent = new Set<string>();
  try {
    while (pendingThumbnails.size) {
      while (gameBusy()) await waitForGameIdle();
      const [name, items] = pendingThumbnails.entries().next().value!;
      const unique = new Map<string, [string, number]>();
      for (const { path, edge } of items) {
        if (!path || !isLocalArt(path)) continue;
        const pixels = roundUp(edge);
        unique.set(`${pixels}|${path}`, [path, pixels]);
      }
      const signature = [...unique.keys()].join("\n");
      if (lastPrepared.get(name) === signature) {
        pendingThumbnails.delete(name);
        continue;
      }
      const todo = [...unique].filter(([key]) => !sent.has(key));
      let failed = false;
      for (let i = 0; i < todo.length; i += THUMBNAIL_BATCH) {
        while (gameBusy()) await waitForGameIdle();
        if (pendingThumbnails.get(name) !== items) break;
        const batch = todo.slice(i, i + THUMBNAIL_BATCH);
        try {
          await invoke<number>("prepare_art_thumbs", { items: batch.map(([, item]) => item) });
          for (const [key] of batch) sent.add(key);
        } catch {
          // Allow a later request to retry this list. Other batches and views can still run.
          failed = true;
        }
      }
      if (pendingThumbnails.get(name) !== items) continue;
      pendingThumbnails.delete(name);
      if (!failed) lastPrepared.set(name, signature);
    }
  } finally {
    preparing = false;
  }
}
