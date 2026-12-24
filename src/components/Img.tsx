import { AsterLoader } from "./AsterLoader";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { api, toSrc } from "../api";
import { artEdge, isDecoded, isScalableArt, isThumbSrc, rememberDecoded, thumbSrc, trackOnscreen } from "../artLoader";
import { logoViewBox } from "../util";
import { useHeroCrop } from "../heroArtwork";

const reported = new Set<string>();
const imagesWaiting = new WeakMap<Element, () => void>();
let sharedObserver: IntersectionObserver | undefined;

// Andrea, 14 Dec: in a Home row the covers after the last one on screen were never asked for: the row clips
// them, so the screen-wide watch below does not see them until they are scrolled in, and moving along the row
// showed an empty tile. A row watches its own tiles and asks for those up to five places past its edge; it
// starts doing so when the row itself comes near the screen, so rows far down the page still wait.
type Row = { near: boolean; pending: Set<Element>; observer: IntersectionObserver };
const rows = new WeakMap<Element, Row>();
function loadWatched(target: Element) {
  const load = imagesWaiting.get(target);
  imagesWaiting.delete(target);
  load?.();
}
function watchInRow(rail: Element, element: Element): Row {
  let row = rows.get(rail);
  if (!row) {
    const tile = element.closest(".home-shelf-track > *") ?? element;
    const ahead = Math.ceil((tile.getBoundingClientRect().width || 240) * 5.6);
    const state: Row = { near: false, pending: new Set(), observer: new IntersectionObserver((entries, observer) => {
      for (const { isIntersecting, target } of entries) {
        if (!isIntersecting) continue;
        observer.unobserve(target);
        if (state.near) loadWatched(target);
        else state.pending.add(target);
      }
    }, { root: rail, rootMargin: `1200px ${ahead}px` }) };
    rows.set(rail, row = state);
    watchImage(rail, () => {
      state.near = true;
      state.pending.forEach(loadWatched);
      state.pending.clear();
    }, false);
  }
  row.observer.observe(element);
  return row;
}

function watchImage(element: Element, show: () => void, inRow = true) {
  const rail = inRow ? element.closest("[data-home-shelf]") : null;
  if (rail) {
    imagesWaiting.set(element, show);
    const row = watchInRow(rail, element);
    return () => {
      imagesWaiting.delete(element);
      row.pending.delete(element);
      row.observer.unobserve(element);
    };
  }
  sharedObserver ??= new IntersectionObserver((entries, observer) => {
    for (const { isIntersecting, target } of entries) {
      if (!isIntersecting) continue;
      const load = imagesWaiting.get(target);
      imagesWaiting.delete(target);
      observer.unobserve(target);
      load?.();
    }
  }, { rootMargin: "1200px" });
  const observer = sharedObserver;
  imagesWaiting.set(element, show);
  observer.observe(element);
  return () => {
    imagesWaiting.delete(element);
    observer.unobserve(element);
  };
}

interface Attempt {
  key: string;
  index: number;
  /** The scaled copy of this candidate failed: its original is tried before the next candidate. */
  original: boolean;
  failedCrop?: boolean;
  loaded: boolean;
  viewBox: string | null;
}

/**
 * Tries each candidate in order; renders `fallback` once all of them fail.
 *
 * `lazy` uses our own IntersectionObserver rather than `loading="lazy"`: WebView2 swaps
 * native lazy images for placeholders and defers their load events, which left covers
 * (revealed on load) invisible.
 */
export function Img({
  srcs,
  className,
  fallback = null,
  lazy = false,
  trim = false,
  hero,
  onLoad,
  showLoading = false,
  cacheLocalCover = false,
  tilePreview = false,
  storePortrait = false,
  requireShape,
  decodeBeforeReveal = false,
  keepDecoded = false,
  edge: askedEdge = 0,
}: {
  srcs: string[];
  className?: string;
  fallback?: ReactNode;
  lazy?: boolean;
  /** Crop transparent margins (store logos). */
  trim?: boolean;
  /** Show the 16:9 composition of a hero. A URL may supply the full-size file behind a thumbnail. */
  hero?: true | string;
  showLoading?: boolean;
  /** Local art comes as a scaled copy (artLoader.ts) sized for a large cover… */
  cacheLocalCover?: boolean;
  /** …or for a tile. */
  tilePreview?: boolean;
  storePortrait?: boolean;
  requireShape?: "square" | "portrait" | "landscape";
  /** Wait for this element's decoded pixels even if its URL was preloaded elsewhere. */
  decodeBeforeReveal?: boolean;
  /** Reuse already decoded pixels when a small, unscaled tile is remounted. */
  keepDecoded?: boolean;
  /** …or to this long edge, in pixels, where the grid knows how large it shows them (the Library). */
  edge?: number;
  onLoad?: (src: string, dimensions: { width: number; height: number }, cropped: boolean, original: string) => void;
}) {
  const key = (storePortrait ? "portrait:" : "") + srcs.join("|");
  const [attempt, setAttempt] = useState<Attempt>({ key, index: 0, original: false, loaded: false, viewBox: null });
  // Reset synchronously when the candidates change, so a stale "loaded" never leaks across.
  const cur = attempt.key === key ? attempt : { key, index: 0, original: false, loaded: false, viewBox: null };
  if (cur !== attempt) setAttempt(cur);
  const update = (patch: Partial<Attempt>) => setAttempt((a) => (a.key === key ? { ...a, ...patch } : a));

  const candidate = srcs[cur.index] ?? "";
  const edge = cacheLocalCover && isScalableArt(candidate) ? (askedEdge || (tilePreview ? artEdge.cover() : artEdge.large())) : 0;
  const scaled = edge && !cur.original ? thumbSrc(candidate, edge, storePortrait) : "";
  const fallbackSrc = scaled || (candidate ? toSrc(candidate) : "");
  // Decoded already (shown before, or preloaded by the grid): no waiting for it to come into view,
  // and it comes with its tile instead of fading in again.
  const fallbackWarm = !!fallbackSrc && !trim && !requireShape && !decodeBeforeReveal && isDecoded(fallbackSrc);
  const [visible, setVisible] = useState(!lazy || fallbackWarm);
  const fullHero = typeof hero === "string" && cur.index === 0 ? hero : candidate;
  const crop = useHeroCrop(fullHero, !!hero && (visible || fallbackWarm) && !cur.failedCrop);
  const src = crop ? toSrc(crop.path) : crop === undefined ? "" : fallbackSrc;
  const warm = !!src && !trim && !requireShape && !decodeBeforeReveal && isDecoded(src);
  // Shown once from the decoded copy: shown for good. Without this, a lazy tile that mounted warm
  // (the library had decoded it) went back to its empty placeholder when artLoader let that copy
  // go, and nothing watched the new placeholder any more: an empty tile until Aster restarted.
  if ((!lazy || warm) && !visible) setVisible(true);
  const holder = useRef<HTMLSpanElement>(null);
  const waiting = lazy && !visible && !fallbackWarm;
  useEffect(() => {
    if (!waiting || !holder.current) return;
    return watchImage(holder.current, () => setVisible(true));
  }, [waiting]);
  // A scaled copy that fails is followed by its original, then by the next candidate; neither is
  // "loaded" before its own load event.
  const fail = () => update(crop ? { failedCrop: true, loaded: false }
    : isThumbSrc(src) ? { original: true, loaded: false }
    : { index: cur.index + 1, original: false, failedCrop: false, loaded: false });
  const loaded = warm || cur.loaded;
  // Shown from the decoded copy: remember it here as well, so it stays shown if that copy goes.
  useEffect(() => { if (warm && !cur.loaded) update({ loaded: true }); }, [warm, cur.loaded, key]); // eslint-disable-line react-hooks/exhaustive-deps
  // While this picture is on its way, the grid's preloads wait (artLoader.ts): what is on screen comes first.
  const pending = (visible || warm) && !loaded && isThumbSrc(src) && cur.index < srcs.length;
  useEffect(() => pending ? trackOnscreen() : undefined, [pending, src]);

  if (waiting) return <span ref={holder} className={className} style={{ display: "block" }} />;

  if (cur.index >= srcs.length) {
    // Every candidate failed: worth knowing about on a device we can't look at.
    if (!requireShape && srcs.length && !reported.has(key)) {
      if (reported.size >= 512) reported.clear();
      reported.add(key);
      api.log("warn", `art failed (${className ?? "img"}): ${srcs.map(toSrc).join(" | ")}`);
    }
    return <>{fallback}</>;
  }

  return <>
    {showLoading && !loaded && <span className="artwork-loading" aria-hidden="true"><AsterLoader decorative size="1.35rem" delay={220} /></span>}
    {src && <img
      key={`${key}#${cur.index}#${crop ? "crop" : cur.original ? "original" : "scaled"}`}
      src={src}
      className={`${className ?? ""} ${loaded ? "is-loaded" : ""}`}
      data-hero-crop={!!crop || undefined}
      // Decoded already: painted in the frame it mounts in, never a blank frame first. Otherwise it
      // decodes off the main thread and fades in once ready (onLoad).
      decoding={warm ? "sync" : "async"}
      draggable={false}
      alt=""
      style={crop?.centered ? { aspectRatio: "16 / 9", objectFit: "cover", objectPosition: "center" } : cur.viewBox ? ({ objectViewBox: cur.viewBox } as React.CSSProperties) : undefined}
      onLoad={(e) => {
        const image = e.currentTarget;
        // Steam answers some missing art with a 1×1 placeholder.
        const { naturalWidth, naturalHeight } = image;
        const wrongShape = requireShape === "square" ? naturalWidth !== naturalHeight
          : requireShape === "portrait" ? naturalWidth >= naturalHeight
          : requireShape === "landscape" && naturalWidth <= naturalHeight;
        if (naturalWidth < 8 || (requireShape && naturalHeight < 8) || wrongShape) {
          return update({ index: cur.index + 1, original: false, loaded: false });
        }
        if (trim) {
          // Reveal only once cropped, so the logo doesn't jump in size.
          logoViewBox(src, image).then((viewBox) => update({ viewBox, loaded: true }));
        } else if (!cur.loaded) {
          // Fade in only once decoded: an <img> marked loaded before its pixels exist starts its fade on nothing.
          // A picture that came already decoded (`warm`) is recorded as loaded too: the decoded copy can be
          // let go later (artLoader's budget), and this <img> must not go back to waiting for a load
          // event that already happened — that left covers blank after scrolling or opening a game.
          // decode() can stay pending while WebView2 paints no frames (window hidden or occluded):
          // the load event is proof enough after a moment, so the tile never stays empty.
          let shown = false;
          const show = () => { if (!shown) { shown = true; update({ loaded: true }); } };
          if (decodeBeforeReveal) void image.decode().then(show, fail);
          else {
            void image.decode().then(() => {
              if (keepDecoded && !scaled && image.naturalWidth * image.naturalHeight <= 1024 * 1024) rememberDecoded(src, image);
              show();
            }, show);
            setTimeout(show, 1500);
          }
        }
        if (scaled) rememberDecoded(src, image);
        onLoad?.(src, { width: image.naturalWidth, height: image.naturalHeight }, !!crop, candidate);
      }}
      onError={fail}
    />}
  </>;
}
