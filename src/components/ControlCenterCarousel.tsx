import { useEffect, useRef, useState } from "react";
import { motion, useIsPresent } from "motion/react";
import { toSrc } from "../api";
import { artEdge, isDecoded, isScalableArt, rememberDecoded, thumbSrc } from "../artLoader";

/* The Control Center's paged widgets (News and Your games) turn their pages with one clock and one
   motion. Automatic turns wait for the next picture to download and decode: the card never shows
   its empty surface between two pictures. The page after the shown one (and, while browsing inside
   the widget, the one before) is prepared in the background so the turn is immediate. */

/** Time each page stays on screen. */
export const CAROUSEL_INTERVAL = 7000;
/** Turn of a page: the old one rises and fades out while the new one rises into place. */
export const CAROUSEL_DURATION = .24;
export const CAROUSEL_EASE = [.22, 1, .36, 1] as const;
export const CAROUSEL_SHIFT = 7;

export function carouselMotion(reduced: boolean) {
  return {
    initial: reduced ? false as const : { opacity: 0, y: CAROUSEL_SHIFT },
    animate: { opacity: 1, y: 0 },
    exit: { opacity: 0, y: reduced ? 0 : -CAROUSEL_SHIFT },
    transition: { duration: reduced ? 0 : CAROUSEL_DURATION, ease: CAROUSEL_EASE },
  };
}

// ---- Pictures: downloaded and decoded before they are shown -----------------------------------

const pictures = new Map<string, Promise<string | undefined>>();
const settled = new Map<string, string | undefined>();
/** The decoded images are held so the browser keeps their pixels for the next mount. */
const held: HTMLImageElement[] = [];
const decoded = new Set<string>();

function decodeOne(src: string) {
  return new Promise<HTMLImageElement>((resolve, reject) => {
    const image = new Image();
    image.decoding = "async";
    image.onerror = () => reject(new Error("load"));
    image.onload = () => {
      // Steam answers some missing art with a 1×1 placeholder.
      if (image.naturalWidth < 8) { reject(new Error("placeholder")); return; }
      image.decode().then(() => resolve(image), () => resolve(image));
    };
    image.src = src;
  });
}

/** Addresses to try for a picture: a scaled copy of local art first, then the original. */
export function pictureSources(paths: readonly string[]) {
  return paths.flatMap((path) => isScalableArt(path) ? [thumbSrc(path, artEdge.large()), toSrc(path)] : [toSrc(path)]);
}

/** The first of `sources` that loads and decodes, ready to paint at once; undefined if none does. */
export function decodePicture(sources: readonly string[]): Promise<string | undefined> {
  const key = sources.join("|");
  if (!key) return Promise.resolve(undefined);
  const known = pictures.get(key);
  if (known) return known;
  const attempt = (async () => {
    for (const src of sources) {
      try {
        const image = await decodeOne(src);
        rememberDecoded(src, image);
        decoded.add(src);
        held.push(image);
        if (held.length > 24) held.shift();
        return src;
      } catch { /* next candidate */ }
    }
    return undefined;
  })();
  pictures.set(key, attempt);
  void attempt.then((src) => {
    settled.set(key, src);
    // A picture that failed is asked again next time (the network may be back).
    if (!src) { pictures.delete(key); settled.delete(key); }
  });
  return attempt;
}

/** The decoded picture for `sources`, if it is already known. */
export function readyPicture(sources: readonly string[]) {
  return settled.get(sources.join("|"));
}

export function pictureIsReady(src: string | undefined) {
  return !!src && (decoded.has(src) || isDecoded(src));
}

// ---- Pages ---------------------------------------------------------------------------------

/**
 * Manual turns put the title, dot and command on the same item immediately. Only the automatic
 * clock waits for art. A later selection invalidates any automatic turn still decoding.
 */
export function useCarousel<T>({ items, keyOf, prepare, paused, reduced, initialKey, onShow }: {
  items: readonly T[];
  keyOf: (item: T) => string;
  prepare: (item: T) => Promise<unknown>;
  paused: boolean;
  reduced: boolean;
  initialKey?: string | null;
  onShow?: (item: T) => void;
}) {
  const [shownKey, setShownKey] = useState<string | null>(initialKey ?? null);
  const found = items.findIndex((item) => keyOf(item) === shownKey);
  const index = found < 0 ? 0 : found;
  const shown = items[index] as T | undefined;
  const [, setPrepared] = useState(0);
  const ticket = useRef(0);
  const latest = useRef({ items, index, keyOf, prepare, onShow });
  latest.current = { items, index, keyOf, prepare, onShow };

  const go = (target: number) => {
    const item = items[target];
    if (item === undefined) return;
    ticket.current++;
    setShownKey(keyOf(item));
    onShow?.(item);
  };

  // Browsing inside the widget stops the clock, and cancels a turn that was waiting for its picture.
  useEffect(() => { if (paused) ticket.current += 1; }, [paused]);

  // The clock restarts with every page shown, so a page chosen by hand gets its full time too.
  const shownId = shown === undefined ? null : keyOf(shown);
  useEffect(() => {
    if (items.length < 2 || reduced || paused) return;
    let timer = 0;
    const tick = () => {
      if (document.hidden) { timer = window.setTimeout(tick, CAROUSEL_INTERVAL); return; }
      const current = latest.current;
      if (current.items.length < 2) return;
      const next = current.items[(current.index + 1) % current.items.length];
      const key = current.keyOf(next);
      const own = ++ticket.current;
      void current.prepare(next).catch(() => undefined).then(() => {
        if (own !== ticket.current) return;
        const fresh = latest.current;
        const item = fresh.items.find(candidate => fresh.keyOf(candidate) === key);
        if (item === undefined) return;
        setShownKey(key);
        fresh.onShow?.(item);
      });
    };
    timer = window.setTimeout(tick, CAROUSEL_INTERVAL);
    return () => {
      window.clearTimeout(timer);
      // A decode can outlive its timer and even the dashboard that owned it.
      ticket.current++;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shownId, items.length, reduced, paused]);

  // The shown page's own picture (the first one has had no turn to wait for it), then the neighbours.
  useEffect(() => {
    if (shown === undefined) return;
    let active = true;
    void prepare(shown).catch(() => undefined).then(() => { if (active) setPrepared((value) => value + 1); });
    if (items.length > 1) {
      void prepare(items[(index + 1) % items.length]).catch(() => undefined);
      if (paused) void prepare(items[(index - 1 + items.length) % items.length]).catch(() => undefined);
    }
    return () => { active = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shownId, items.length, paused]);

  return { shown, index, go };
}

/**
 * A picture that fills its frame and turns with the page. It is drawn over the one it replaces, and
 * the one leaving stays opaque under it until it is covered: no frame of the turn shows the empty card.
 */
export function CarouselPicture({ src, reduced, className }: { src: string | undefined; reduced: boolean; className?: string }) {
  const present = useIsPresent();
  const [loaded, setLoaded] = useState(() => pictureIsReady(src));
  const visible = loaded || pictureIsReady(src);
  const motionProps = carouselMotion(reduced);
  return <motion.span className={`cc-carousel-picture${className ? " " + className : ""}`} aria-hidden="true"
    style={{ zIndex: present ? 1 : 0 }}
    initial={motionProps.initial} animate={motionProps.animate}
    variants={{ leave: ({ covered }: { covered: boolean }) => ({
      opacity: covered && !reduced ? 1 : 0, y: reduced ? 0 : -CAROUSEL_SHIFT,
    }) }}
    exit="leave" transition={motionProps.transition}>
    {src && <img src={src} alt="" decoding="sync" draggable={false} className={visible ? "is-loaded" : undefined}
      onLoad={(event) => {
        if (visible) return;
        const image = event.currentTarget;
        void image.decode().catch(() => {}).then(() => setLoaded(true));
      }} />}
  </motion.span>;
}
