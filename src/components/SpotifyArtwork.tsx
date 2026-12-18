import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { FitTitle } from "./FitTitle";
import { MusicHomeBackdropFrame } from "./MusicHomeHero";
import { decodedImageWidth } from "../artLoader";
import { accentForImage } from "../util";
import "./spotify-artwork.css";

/* Spotify pictures are fetched and decoded before they are shown, so a page never paints a
   half-loaded picture, a smaller size first or the previous selection's picture: until the
   right one is ready the place shows the loading waves, then the picture fades in. */

const ready = new Map<string, number>();
/** When a picture failed. A failure is only believed for a while: a picture that failed
    while the network was down, or the CDN was slow to answer, is fetched again later. */
const failedAt = new Map<string, number>();
const FAILURE_TTL = 30_000;
const IMAGE_TIMEOUT = 12_000;
const loading = new Map<string, { image: HTMLImageElement; job: Promise<boolean> }>();
const pictureWidth = (url: string) => ready.get(url) ?? decodedImageWidth(url);
const failed = {
  has(url: string) {
    const at = failedAt.get(url);
    if (at === undefined) return false;
    if (Date.now() - at < FAILURE_TTL) return true;
    failedAt.delete(url);
    return false;
  },
  add(url: string) {
    if (failedAt.size > 400) failedAt.delete(failedAt.keys().next().value!);
    failedAt.set(url, Date.now());
  },
};

/** Fetches and decodes `url` once. Resolves to whether it can be shown. */
export function preloadImage(url: string, speculative = false): Promise<boolean> {
  if (pictureWidth(url)) return Promise.resolve(true);
  if (failed.has(url)) return Promise.resolve(false);
  const pending = loading.get(url);
  if (pending) {
    if (!speculative) pending.image.fetchPriority = "high";
    return pending.job;
  }
  const image = new Image();
  image.decoding = "async";
  image.fetchPriority = speculative ? "low" : "high";
  const job = new Promise<boolean>((resolve) => {
    let done = false;
    const finish = (width = 0) => {
      if (done) return;
      done = true;
      window.clearTimeout(timeout);
      image.onload = image.onerror = null;
      if (width >= 8) {
        if (ready.size >= 600) ready.delete(ready.keys().next().value!);
        ready.set(url, width);
      } else {
        failed.add(url);
      }
      resolve(width >= 8);
    };
    const timeout = window.setTimeout(() => { finish(); image.removeAttribute("src"); }, IMAGE_TIMEOUT);
    image.onload = () => {
      // Some image hosts answer a missing picture with a 1×1 placeholder.
      const width = image.naturalWidth;
      if (width < 8) { finish(); return; }
      void image.decode().catch(() => {}).then(() => finish(width));
    };
    image.onerror = () => finish();
    image.src = url;
  }).finally(() => { loading.delete(url); });
  loading.set(url, { image, job });
  return job;
}

let nearbyImages: string[] = [];
let nearbyLoads = 0;
function prepareNearbyImages() {
  while (nearbyImages.length && nearbyLoads < 3) {
    const url = nearbyImages.shift()!;
    if (ready.has(url) || failed.has(url) || loading.has(url)) continue;
    nearbyLoads++;
    void preloadImage(url, true).finally(() => {
      nearbyLoads--;
      prepareNearbyImages();
    });
  }
}

/** Warms only the current neighbourhood while leaving visible artwork free to load at once. */
export function preloadImages(urls: string[]) {
  nearbyImages = [...new Set(urls)];
  prepareNearbyImages();
}

type Choice = { key: string | null; src?: string; width?: number; settled: boolean };

/** What the candidates decide right now: the first that is ready, unless an earlier (sharper)
    one is still loading. */
function decide(candidates: readonly string[], allowReadyFallback: boolean): Pick<Choice, "src" | "width" | "settled"> {
  let pending = false;
  for (const url of candidates) {
    const width = pictureWidth(url);
    if (width) return { src: url, width, settled: !pending };
    if (!failed.has(url)) {
      if (!allowReadyFallback) return { settled: false };
      pending = true;
    }
  }
  return { settled: !pending };
}

/** Resolves false after `ms` without settling the load itself, which goes on in the background. */
function within(job: Promise<boolean>, ms: number) {
  if (!Number.isFinite(ms)) return job;
  return Promise.race([job, new Promise<boolean>((resolve) => window.setTimeout(() => resolve(false), ms))]);
}

/**
 * The first candidate that loads, in order: the sharpest picture comes first and the
 * others are its fallbacks. `null` candidates mean the page does not know yet which picture
 * it will show, so it keeps waiting instead of guessing. With `patience`, a candidate that
 * has not loaded in that many milliseconds gives way to the next one (it keeps loading, and
 * is used directly the next time).
 */
export function useAwaitedImage(candidates: readonly string[] | null, patience = Infinity, attempt: number | string = 0, allowReadyFallback = false): Choice {
  const key = candidates ? `${attempt}:${allowReadyFallback}#${candidates.join("|")}` : null;
  const initialChoice = () => ({ key, ...(candidates ? decide(candidates, allowReadyFallback) : { settled: false }) });
  const [choice, setChoice] = useState<Choice>(initialChoice);
  const current = choice.key === key ? choice : initialChoice();
  if (current !== choice) setChoice(current);
  useEffect(() => {
    if (!candidates || current.settled) return;
    let live = true;
    void (async () => {
      for (const url of candidates) {
        if (!live) return;
        if (await within(preloadImage(url), patience) || pictureWidth(url)) {
          if (live) setChoice({ key, src: url, width: pictureWidth(url), settled: true });
          return;
        }
      }
      if (live) setChoice({ key, settled: true });
    })();
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return current;
}

const ease = [.2, .7, .2, 1] as const;
/** Spot5's cross-fade curve for content that replaces its skeleton. */
const smoothstep = (t: number) => t * t * (3 - 2 * t);

/* ---- The band of light of the loading skeleton ----
   One clock for the whole page: each frame it places the band (30% of the page wide, its
   centre going from the left edge minus half the band to the right edge plus half, with
   smoothstep, every 1.7 s) and tells each bone where the band is in its own coordinates.
   Discs get how near the band is to their centre instead, and brighten as a whole. Idle
   when nothing is loading, and off with reduced motion (the bones breathe in CSS). */
const SWEEP_PERIOD = 1700;
const BONES = ".spotify-bone, .spotify-browse .music-provider-item-art.is-awaiting-art:not(:has(> img.is-loaded)):not(:has(> .aster-icon))";
const ROUND_BONES = ".spotify-bone.is-round, .spotify-portrait, .spotify-portrait .spotify-bone";

/** Runs the shared wave phase only for the visible skeletons of the calling page. */
export function useLoadingSweep(root: RefObject<HTMLElement | null>, active: boolean, includeBackdrop = false) {
  useEffect(() => {
    if (!active) return;
    const reduced = matchMedia("(prefers-reduced-motion: reduce)");
    let frame = 0;
    let timer = 0;
    const sweep = (now: number) => {
      const surface = root.current;
      const scope = includeBackdrop ? surface?.closest(".view") ?? surface : surface;
      const bones = document.hidden || reduced.matches ? [] : scope?.querySelectorAll<HTMLElement>(BONES);
      if (!bones?.length) {
        timer = window.setTimeout(() => { frame = requestAnimationFrame(sweep); }, 250);
        return;
      }

      const width = window.innerWidth;
      const height = window.innerHeight;
      const half = Math.max(width * .3 * .5, 8);
      const centre = -half + (width + 2 * half) * smoothstep((now % SWEEP_PERIOD) / SWEEP_PERIOD);
      const visible = Array.from(bones, bone => ({ bone, box: bone.getBoundingClientRect() })).filter(({ box }) =>
        box.width > 0 && box.height > 0 && box.right > 0 && box.bottom > 0 && box.left < width && box.top < height);
      for (const { bone, box } of visible) {
        if (bone.matches(ROUND_BONES)) {
          const near = Math.max(0, 1 - Math.abs(centre - (box.left + box.width / 2)) / half);
          bone.style.setProperty("--sweep-near", near.toFixed(3));
        } else {
          bone.style.setProperty("--sweep-x", `${(centre - half - box.left).toFixed(1)}px`);
        }
      }
      frame = requestAnimationFrame(sweep);
    };
    frame = requestAnimationFrame(sweep);
    return () => {
      cancelAnimationFrame(frame);
      window.clearTimeout(timer);
    };
  }, [active, includeBackdrop, root]);
}

/** A bone of the loading skeleton: the shape of something still loading, with the waves. */
export function Bone({ className = "", style, round }: { className?: string; style?: CSSProperties; round?: boolean }) {
  return <span className={`spotify-bone${round ? " is-round" : ""} ${className}`} style={style} aria-hidden="true" />;
}

export function BackdropLoadingWaves({ waiting, className = "" }: { waiting: boolean; className?: string }) {
  const reduce = useReducedMotion();
  return <AnimatePresence initial={false}>
    {waiting && <motion.span key="waves" className={`spotify-backdrop-waves spotify-bone ${className}`} aria-hidden="true"
      initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduce ? 0 : .3 }} />}
  </AnimatePresence>;
}

/**
 * A picture inside a fixed frame: the waves while it loads, then a fade. A different picture
 * fades the previous one out over the waves first; it never shows in its place.
 */
export function AwaitedPicture({ candidates, className = "", fallback, onSettled, allowReadyFallback = false }: {
  candidates: readonly string[] | null;
  className?: string;
  /** Shown when no candidate loads (or there is none). */
  fallback?: ReactNode;
  onSettled?: (choice: Choice) => void;
  allowReadyFallback?: boolean;
}) {
  const reduce = useReducedMotion();
  const choice = useAwaitedImage(candidates, Infinity, 0, allowReadyFallback);
  const waiting = !choice.settled && !choice.src;
  useEffect(() => { if (choice.settled) onSettled?.(choice); }, [choice.settled, choice.src]); // eslint-disable-line react-hooks/exhaustive-deps
  return <span className={`spotify-picture ${className}`} data-state={waiting ? "loading" : choice.src ? "ready" : "empty"} aria-hidden="true">
    <AnimatePresence initial={false}>
      {waiting && <motion.span key="waves" className="spotify-picture-waves spotify-bone"
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduce ? 0 : .28 }} />}
    </AnimatePresence>
    {!waiting && !choice.src && fallback}
    <AnimatePresence initial={false}>
      {choice.src && <motion.img key={choice.src} src={choice.src} alt="" draggable={false} decoding="async"
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduce ? 0 : .38, ease }} />}
    </AnimatePresence>
  </span>;
}

/* The colour of a picture, for pages that draw Spotify's colour header instead of a picture.
   Sampled once per picture (a 24×36 copy), as the player tint does. */
const tints = new Map<string, Promise<string | null>>();
const tintsKnown = new Map<string, string | null>();
function pictureTint(url: string): Promise<string | null> {
  let job = tints.get(url);
  if (!job) {
    job = accentForImage(url, true).catch(() => null).then((color) => {
      if (tintsKnown.size > 200) tintsKnown.delete(tintsKnown.keys().next().value!);
      tintsKnown.set(url, color);
      return color;
    });
    tints.set(url, job);
    if (tints.size > 200) tints.delete(tints.keys().next().value!);
  }
  return job;
}
type Tint = { key: string | null; color?: string; settled: boolean };
/** The colour of `url`; `settled` once it is known (or cannot be). `null` waits. */
function usePictureTint(url: string | null | undefined): Tint {
  const key = url ?? null;
  const known = (): Tint => key && tintsKnown.has(key) ? { key, color: tintsKnown.get(key) ?? undefined, settled: true } : { key, settled: url === undefined };
  const [tint, setTint] = useState<Tint>(known);
  const current = tint.key === key ? tint : known();
  if (current !== tint) setTint(current);
  useEffect(() => {
    if (!key || current.settled) return;
    let live = true;
    void pictureTint(key).then((color) => { if (live) setTint({ key, color: color ?? undefined, settled: true }); });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return current;
}

/** Spotify draws its 2660 px headers across a 4K screen. Below that proportion use a wash. */
const headerWidth = () => typeof window === "undefined" ? 0 : window.innerWidth * (window.devicePixelRatio || 1) * .6;

/** The full-page picture behind a Spotify page, with the parallax of the local pages.
    `background` and `artist` draw a wide header picture sharp across the top, as Spotify's
    header image; `color` draws Spotify's colour header (the colour of the cover fading into
    the page) and `cover` a blurred wash of the cover, for albums only. A header picture too
    small for the screen is never stretched over it: the page gets the colour header instead. */
export function SpotifyBackdrop({ candidates, variant, viewport, tintSource, onSharpness }: {
  /** `null` while the page still decides which picture it shows. For `color`, the pictures
      the colour is taken from (the first one). */
  candidates: readonly string[] | null;
  variant: "artist" | "background" | "cover" | "color";
  viewport: RefObject<HTMLDivElement | null>;
  /** The picture whose colour stands in for a header picture that cannot be drawn. */
  tintSource?: string | null;
  /** Tells the page whether the picture was sharp enough to draw across it. */
  onSharpness?: (sharp: boolean) => void;
}) {
  const reduce = useReducedMotion();
  const layer = useRef<HTMLDivElement>(null);
  const colorOnly = variant === "color";
  const choice = useAwaitedImage(colorOnly ? (candidates ? [] : null) : candidates, Infinity, 0, variant === "artist");
  useLayoutEffect(() => {
    const scroll = viewport.current;
    const image = layer.current;
    if (!scroll || !image) return;
    const update = () => { image.style.translate = `0 -${scroll.scrollTop}px`; };
    update();
    scroll.addEventListener("scroll", update, { passive: true });
    return () => scroll.removeEventListener("scroll", update);
  }, [viewport]);
  // A header picture is drawn up to 1.7 times its size, as Spotify draws its 2660 px headers
  // on a 4K screen; smaller ones would look soft, so the colour header replaces them.
  const wide = variant === "artist" || variant === "background";
  const sharp = wide && !!choice.width && choice.width >= headerWidth();
  const washed = colorOnly || (wide && choice.settled && !sharp);
  const tint = usePictureTint(!washed ? undefined : colorOnly ? (candidates ? candidates[0] ?? undefined : null) : (tintSource ?? choice.src ?? undefined));
  const settled = colorOnly ? !!candidates && tint.settled : choice.settled && (!washed || tint.settled);
  const shown = washed ? "color" : variant;
  const picture = !washed && choice.src;
  useEffect(() => { if (choice.settled) onSharpness?.(!!choice.src && sharp); }, [choice.settled, choice.src, sharp]); // eslint-disable-line react-hooks/exhaustive-deps
  return <div className="music-bp-collection-backdrop spotify-backdrop" data-collection={shown === "artist" ? "artist" : "remote"} data-backdrop={shown} aria-hidden="true">
    <div className="music-bp-artist-background" ref={layer}>
      <BackdropLoadingWaves waiting={!settled} />
      <AnimatePresence initial={false}>
        {settled && washed && tint.color && <motion.span key={"tint:" + tint.color} className="spotify-backdrop-tint"
          style={{ "--spotify-tint": tint.color } as CSSProperties}
          initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduce ? 0 : .5, ease }} />}
      </AnimatePresence>
      <AnimatePresence initial={false}>
        {picture && <motion.img key={choice.src + shown} src={choice.src} alt="" draggable={false} decoding="async"
          initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduce ? 0 : .5, ease }} />}
      </AnimatePresence>
    </div>
  </div>;
}

export type SpotifyHeroItem = {
  key: string;
  kicker?: string;
  title: string;
  subtitle?: string;
  description?: string;
  /** Candidates for the picture behind the Home, sharpest first; `null` while unknown. */
  images: string[] | null;
  /** The card's own cover, sharpest first: shown as the local Home shows a record when the
      pictures above are unknown for too long or none of them loads. */
  cover?: string[];
  /** `images` starts with a wide banner rather than a square picture. */
  wide?: boolean;
  /** The card is an artist: its square portrait is framed higher, on the face, as the local Home does. */
  portrait?: boolean;
};

export type SpotifyHomePicture = { key: string; src: string; width?: number; wide: boolean; portrait?: boolean };

/** How long the hero waits for a card's header picture to be known before it shows the
    card's cover instead (the header then fades in over it if it arrives). */
const HEADER_PATIENCE = 900;
/** How long one picture may take before the hero tries the next candidate. */
const PICTURE_PATIENCE = 6000;

/**
 * The selected card's picture behind the Spotify Home, framed exactly as the local music Home
 * frames its pictures (the same component and styles: MusicHomeBackdropFrame). The sharpest
 * candidate is fetched and decoded first, then fades in over the previous one; the page never
 * goes empty in between, and moving quickly along a row settles on the last card. When the
 * card's header picture is unknown for too long, or none of its candidates loads, its own
 * cover stands in, as the local Home draws a record.
 */
export function SpotifyHomeBackdrop({ item, visible, currentPicture, handoff, artistDetail, artistBanners, viewport }: {
  item?: SpotifyHeroItem;
  visible: boolean;
  currentPicture: RefObject<SpotifyHomePicture | undefined>;
  handoff?: SpotifyHomePicture;
  artistDetail?: boolean;
  artistBanners?: readonly string[];
  viewport: RefObject<HTMLDivElement | null>;
}) {
  const active = visible && item ? item : undefined;
  const key = active?.key ?? null;
  const known = !!active?.images;
  // The card whose header picture took too long to be known: its cover is shown meanwhile.
  const [impatient, setImpatient] = useState<string | null>(null);
  useEffect(() => {
    if (!key || known) return;
    const timer = window.setTimeout(() => setImpatient(key), HEADER_PATIENCE);
    return () => window.clearTimeout(timer);
  }, [key, known]);
  const cover = active?.cover ?? [];
  const shown = useRef<SpotifyHomePicture>(undefined);
  const lastHandoff = useRef<SpotifyHomePicture>(undefined);
  const retained = handoff && lastHandoff.current === handoff ? shown.current ?? handoff : handoff;
  const sharp = (picture: SpotifyHomePicture) => picture.wide && (picture.width ?? 0) >= headerWidth();
  // A fast open can hand the detail a portrait before the artist's banner replies.
  const upgrade = retained && artistDetail && !sharp(retained)
    ? artistBanners?.filter((url) => url !== retained.src) : undefined;
  const candidates = !active ? upgrade?.length ? upgrade : null
    : active.images ? [...new Set([...active.images, ...cover])]
    : impatient === active.key ? cover : null;
  // Nothing loaded on Home (the network was down, say): try again once failures expire.
  const [attempt, setAttempt] = useState(0);
  const choice = useAwaitedImage(candidates, handoff ? Infinity : PICTURE_PATIENCE, handoff ? "artist:" + handoff.key : attempt);
  const empty = !!active && !!candidates?.length && choice.settled && !choice.src;
  useEffect(() => {
    if (!empty) return;
    const timer = window.setTimeout(() => setAttempt((value) => value + 1), FAILURE_TTL + 250);
    return () => window.clearTimeout(timer);
  }, [empty, choice.key]);
  const waiting = !!active && !choice.settled;
  // While the next card's picture is still on its way the one shown stays, and the two cross-fade
  // once it is ready: the page never goes black in between.
  lastHandoff.current = handoff;
  if (handoff) {
    shown.current = upgrade?.length && choice.src && (choice.width ?? 0) >= headerWidth()
      ? { key: handoff.key, src: choice.src, width: choice.width, wide: true }
      : retained;
  } else if (active && choice.src) {
    // A wide banner is never framed as a portrait, even on an artist's card.
    const wide = !!active.wide && !!active.images?.includes(choice.src) && !cover.includes(choice.src);
    shown.current = { key: active.key, src: choice.src, width: choice.width, wide, portrait: active.portrait && !wide };
  } else if (!waiting) shown.current = undefined;
  const frame = visible || handoff ? shown.current : undefined;
  useLayoutEffect(() => { currentPicture.current = visible ? frame : undefined; }, [currentPicture, frame, visible]);

  // Keep the Home's decoded <img> mounted on the details page. Only its framing changes.
  // A square cover or a small banner can tint the page as a wash without stretching it sharp.
  const detail = handoff && frame && (sharp(frame)
    ? artistDetail ? "artist" : "background" : "cover");
  const inDetail = !!detail;
  const frameRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const scroll = viewport.current;
    const layer = frameRef.current;
    if (!inDetail || !scroll || !layer) return;
    const update = () => layer.style.setProperty("--spotify-backdrop-scroll", `${-scroll.scrollTop}px`);
    const first = requestAnimationFrame(update);
    scroll.addEventListener("scroll", update, { passive: true });
    return () => {
      cancelAnimationFrame(first);
      scroll.removeEventListener("scroll", update);
      layer.style.removeProperty("--spotify-backdrop-scroll");
    };
  }, [inDetail, viewport]);
  return <MusicHomeBackdropFrame className={"spotify-home-backdrop" + (detail ? " music-bp-collection-backdrop spotify-backdrop" : "")}
    image={frame?.src} portrait={frame?.portrait} itemKey={frame?.key} waiting={waiting}
    visible={visible || !!handoff} detail={detail} frameRef={frameRef} />;
}

/**
 * Title block of the selected card at the top of the Spotify Home. Its height never depends
 * on the card: moving along a row only cross-fades the text, so nothing below it moves.
 */
export function SpotifyHomeHero({ item, visible, reserveSpace = false }: {
  item?: SpotifyHeroItem; visible: boolean; reserveSpace?: boolean;
}) {
  const reduce = useReducedMotion();
  const fade = { duration: reduce ? .1 : .2, ease: "easeOut" } as const;
  const shown = visible && !!item;
  return <motion.section className="music-home-hero spotify-home-hero" aria-live="polite" aria-hidden={!shown}
    initial={false} style={reserveSpace ? { minHeight: "max-content" } : undefined}
    animate={{ opacity: shown ? 1 : 0, height: reserveSpace || shown ? "auto" : 0 }}
    transition={{ duration: reduce ? 0 : .5, ease, height: reserveSpace ? { duration: 0 } : undefined }}>
    <div className="spotify-home-hero-frame">
      <AnimatePresence initial={false} mode="wait">
        {item && <motion.div key={item.key} className="music-home-hero-text spotify-home-hero-text"
          initial={{ opacity: 0, y: reduce ? 0 : 10 }} animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: reduce ? 0 : -6, transition: { duration: reduce ? .08 : .1, ease: "easeIn" } }} transition={fade}>
          {item.kicker && <p className="music-home-hero-kicker">{item.kicker}</p>}
          <FitTitle text={item.title} />
          {item.subtitle && <p className="music-home-hero-subtitle">{item.subtitle}</p>}
          {item.description && <p className="music-home-hero-description">{item.description}</p>}
        </motion.div>}
      </AnimatePresence>
    </div>
  </motion.section>;
}

/**
 * The content of a page, or Aster waiting for it. Content that is already known when the page
 * opens (the previous session's) is drawn at once, without any entrance. Content that arrives
 * later cross-fades in (0.28 s, smoothstep, as Spot5's Skeleton) and its sections rise into
 * place one after another.
 */
export function LoadingStack({ loaded, placeholder, children, className = "", inert }: {
  loaded: boolean; placeholder?: ReactNode; children?: ReactNode; className?: string; inert?: boolean;
}) {
  const reduce = useReducedMotion();
  const loadedAtMount = useRef(loaded).current;
  return <div className={`spotify-stack ${className}`} inert={inert}>
    <AnimatePresence initial={false}>
      {!loaded && placeholder != null && <motion.div key="waiting" className="spotify-stack-layer spotify-waiting"
        initial={{ opacity: 1 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduce ? .12 : .2, ease: smoothstep }}>
        {placeholder}
      </motion.div>}
    </AnimatePresence>
    {loaded && <motion.div key="content" className={"spotify-stack-layer" + (loadedAtMount ? "" : " is-entering")}
      initial={loadedAtMount ? false : { opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: reduce ? .12 : .28, ease: smoothstep }}>
      {children}
    </motion.div>}
  </div>;
}
