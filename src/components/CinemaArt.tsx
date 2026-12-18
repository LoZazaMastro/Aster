import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { idleFor, isFastNavigation } from "../input";

/** The provider size a frame `width` CSS pixels wide asks for: device pixels, in buckets of 64 so a frame
 *  that breathes (a focus scale, a resize) doesn't ask again. The background preloader uses the same. */
export function artworkPixels(width: number) {
  const pixels = Math.ceil(width * (window.devicePixelRatio || 1));
  return pixels > 0 ? Math.ceil(pixels / 64) * 64 : 0;
}

/* ---- Pictures fetched and decoded in the background ----
   While Stremio is browsed, every poster of every row is downloaded and decoded ahead of the tiles,
   a few at a time and only when the main thread is idle: decode() runs off the main thread, and a tile
   that then asks for the same address gets a picture that is already there, from its first frame.
   The decoded images are kept (the most recent ones) so the browser keeps them in its memory cache. */
const DECODED_LIMIT = 480;
const DECODED_BYTES_LIMIT = 64 * 1024 * 1024;
const PARALLEL = 3;
const decodedArt = new Map<string, HTMLImageElement>();
let decodedBytes = 0;
const failedArt = new Set<string>();
// Neighbouring title logos come first, then posters for the loaded rows, then upcoming rows.
// Each call replaces its own lane.
const lanes = { logos: [] as string[], rows: [] as string[], ahead: [] as string[] };
const loading = new Set<string>();
const idle = (run: () => void) => typeof requestIdleCallback === "function"
  ? requestIdleCallback(run, { timeout: 600 }) : window.setTimeout(run, 60);
let scheduled = false;

const decodedListeners = new Map<string, Set<() => void>>();
/** Calls `listener` once `url` has been decoded in the background. */
function onArtworkDecoded(url: string, listener: () => void) {
  const listeners = decodedListeners.get(url) ?? new Set();
  listeners.add(listener);
  decodedListeners.set(url, listeners);
  return () => {
    listeners.delete(listener);
    if (!listeners.size) decodedListeners.delete(url);
  };
}

export const isArtworkDecoded = (url: string | null | undefined) => !!url && decodedArt.has(url);

function remember(url: string, image: HTMLImageElement) {
  const cost = (artwork: HTMLImageElement) => artwork.naturalWidth * artwork.naturalHeight * 4;
  const bytes = cost(image);
  if (bytes > DECODED_BYTES_LIMIT) return;
  const previous = decodedArt.get(url);
  if (previous) decodedBytes -= cost(previous);
  decodedArt.delete(url);
  decodedBytes += bytes;
  decodedArt.set(url, image);
  while (decodedArt.size > DECODED_LIMIT || decodedBytes > DECODED_BYTES_LIMIT) {
    const oldest = decodedArt.entries().next().value;
    if (!oldest) break;
    decodedBytes -= cost(oldest[1]);
    decodedArt.delete(oldest[0]);
  }
}

function pump() {
  if (scheduled || loading.size >= PARALLEL || !(lanes.logos.length || lanes.rows.length || lanes.ahead.length)) return;
  scheduled = true;
  idle(() => {
    scheduled = false;
    while (loading.size < PARALLEL && (lanes.logos.length || lanes.rows.length || lanes.ahead.length)) {
      // Visible artwork loads through the tile. Give input and its animation priority over every speculative decode.
      if (isFastNavigation() || idleFor() < 160) {
        scheduled = true;
        window.setTimeout(() => { scheduled = false; pump(); }, 120);
        return;
      }
      const url = lanes.logos.shift() ?? lanes.rows.shift() ?? lanes.ahead.shift();
      if (!url) return;
      if (decodedArt.has(url) || failedArt.has(url) || loading.has(url)) continue;
      loading.add(url);
      const image = new Image();
      image.decoding = "async";
      image.fetchPriority = "low";
      image.src = url;
      let timeoutId = 0;
      const timeout = new Promise<boolean>((resolve) => {
        timeoutId = window.setTimeout(() => { image.removeAttribute("src"); resolve(false); }, 15000);
      });
      void Promise.race([image.decode().then(() => image.naturalWidth >= 8, () => false), timeout]).then((ok) => {
        window.clearTimeout(timeoutId);
        loading.delete(url);
        if (ok) remember(url, image);
        else {
          failedArt.add(url);
          if (failedArt.size > 1024) failedArt.delete(failedArt.values().next().value!);
        }
        if (ok && decodedArt.has(url)) for (const listener of decodedListeners.get(url) ?? []) listener();
        pump();
      });
    }
  });
}

/** Downloads and decodes `urls` in the background, in this order; a later call reorders what still waits
 *  (the pictures nearest the selection first) and drops what is no longer listed. */
export function preloadArtwork(urls: (string | null | undefined)[], lane: keyof typeof lanes = "rows") {
  const seen = new Set<string>();
  lanes[lane] = urls.filter((url): url is string => {
    if (!url || seen.has(url) || decodedArt.has(url) || failedArt.has(url) || loading.has(url)) return false;
    seen.add(url);
    return true;
  });
  pump();
}

/**
 * Stremio artwork in a fixed frame: Aster's loading wave (the skeleton bone with its band of light)
 * until the picture has decoded, then the picture fades in over it. Never a cut. A picture the
 * background preloader has already decoded is there from the frame's first frame, with no wave.
 *
 * `sources(pixels)` returns the candidates for a frame `pixels` device pixels wide (CSS width ×
 * devicePixelRatio), so each tile asks for the provider size that covers it; the next candidate is
 * tried when one fails, and `fallback` shows once they all have. The frame is measured before the first
 * paint and again when it grows; the size never goes down, so a picture is never swapped for a
 * blurrier one. Offscreen frames start loading when they come within 1200 px of the viewport.
 */
export function CinemaArt({ sources, className = "", fallback, eager = false }: {
  sources: (pixels: number) => (string | null | undefined)[];
  className?: string;
  fallback?: ReactNode;
  eager?: boolean;
}) {
  const frame = useRef<HTMLSpanElement>(null);
  const [pixels, setPixels] = useState(0);
  const [visible, setVisible] = useState(eager);
  useLayoutEffect(() => {
    const node = frame.current;
    if (!node) return;
    const measure = () => {
      // offsetWidth is the layout width: a wheel cover scaled down by a transform still asks for its central size.
      const width = artworkPixels(node.offsetWidth);
      if (width > 0) setPixels((previous) => Math.max(previous, width));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  const list = pixels ? [...new Set(sources(pixels).filter((value): value is string => !!value))] : [];
  const key = list.join("|");
  const [attempt, setAttempt] = useState({ key, index: 0, ready: false });
  let current = attempt.key === key ? attempt : { key, index: 0, ready: false };
  // Already decoded in the background: shown at once, like a picture that has just loaded.
  if (!current.ready && isArtworkDecoded(list[current.index])) current = { ...current, ready: true };
  if (current !== attempt) setAttempt(current);
  const source = visible || current.ready ? list[current.index] : undefined;
  const failed = pixels > 0 && current.index >= list.length;
  // While a sharper size replaces a picture already shown, the old one stays under it.
  const [shown, setShown] = useState<string>();
  // A frame still waiting (a tile scrolled out of sight in its row, which the observer below can't see
  // coming) takes its picture as soon as the background has decoded it: it is already there when the
  // row brings it into view, instead of appearing a frame later.
  const wanted = visible || current.ready ? undefined : list[current.index];
  const [, decodedNow] = useState(0);
  useEffect(() => wanted ? onArtworkDecoded(wanted, () => decodedNow((count) => count + 1)) : undefined, [wanted]);

  useEffect(() => {
    if (visible || current.ready || !frame.current) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) { setVisible(true); observer.disconnect(); }
    }, { rootMargin: "1200px" });
    observer.observe(frame.current);
    return () => observer.disconnect();
  }, [visible, current.ready]);

  return <span ref={frame} className={`cinema-art ${className}`} data-art={current.ready ? "ready" : failed ? "missing" : "loading"}>
    {shown && shown !== source && <img className="cinema-art-image is-under" src={shown} alt="" draggable={false} />}
    {source && <img key={source} className={`cinema-art-image${current.ready ? " is-loaded" : ""}`} src={source} alt="" decoding="async" draggable={false}
      onLoad={(event) => {
        if (event.currentTarget.naturalWidth < 8) { setAttempt({ ...current, index: current.index + 1, ready: false }); return; }
        if (!current.ready) setAttempt({ ...current, ready: true });
        // Only a replacement needs to hold the previous picture through its fade.
        if (!shown) setShown(source);
        else if (shown !== source) window.setTimeout(() => setShown(source), 320);
      }}
      onError={() => setAttempt({ ...current, index: current.index + 1, ready: false })} />}
    {failed && !shown && fallback}
  </span>;
}
