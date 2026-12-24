import { useEffect, useId, useLayoutEffect, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { consoleAspect, PORTRAIT_ASPECT, useEmulationCoverAspects } from "../emulationCovers";
import { t } from "../i18n";
import { isGame, useStore } from "../store";
import type { Game } from "../types";
import { emulationCoverSources, pcCoverSources, CoverPlaceholder } from "./Cover";
import { Img } from "./Img";
import "./cover-tag.css";

/*
 * The player's «Tag» for a game (set in Properties), shown in a small balloon over the cover while the
 * cover is selected with the pad or under the pointer. The balloon is drawn on the app's top layer, so a
 * grid's scroller, the header or the edge of the screen never cut it: it goes above the cover, or below
 * when there is no room above (the first row).
 */

// One balloon at a time: the cover under the pointer wins over the one the pad has selected.
let pointed: string | null = null;
const listeners = new Set<() => void>();
const point = (id: string | null) => {
  if (pointed === id) return;
  pointed = id;
  listeners.forEach((listener) => listener());
};
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};

/** The layer the balloons are drawn on: the app root, so the theme's colours apply. */
const layer = () => document.querySelector<HTMLElement>(".app") ?? document.body;

/** Rendered by a cover whose game has a tag. `frame` is the cover's picture. */
export function CoverTag({ tag, focused, frame }: { tag: string; focused: boolean; frame: RefObject<HTMLElement | null> }) {
  const id = useId();
  const state = useSyncExternalStore(subscribe, () => pointed === id ? "self" : pointed ? "other" : "none");
  useEffect(() => {
    const element = frame.current;
    if (!element) return;
    const enter = () => point(id);
    const leave = () => { if (pointed === id) point(null); };
    element.addEventListener("pointerenter", enter);
    element.addEventListener("pointerleave", leave);
    return () => {
      element.removeEventListener("pointerenter", enter);
      element.removeEventListener("pointerleave", leave);
      leave();
    };
  }, [frame, id]);
  const shown = state === "self" || (focused && state === "none");
  return createPortal(<AnimatePresence>{shown && <FloatingTag key="tag" text={tag} anchor={frame} />}</AnimatePresence>, layer());
}

/** Where the balloon may go: inside the grid's scroller and under the top bar. */
function limits(anchor: HTMLElement) {
  let top = 0;
  let bottom = window.innerHeight;
  for (let node = anchor.parentElement; node && node !== document.body; node = node.parentElement) {
    const overflow = getComputedStyle(node).overflowY;
    if (overflow === "auto" || overflow === "scroll") {
      const box = node.getBoundingClientRect();
      top = Math.max(top, box.top);
      bottom = Math.min(bottom, box.bottom);
      break;
    }
  }
  const bar = document.querySelector<HTMLElement>(".topbar");
  if (bar && bar.offsetParent !== null) top = Math.max(top, bar.getBoundingClientRect().bottom);
  return { top, bottom };
}

const EDGE = 8;

/**
 * The balloon is part of the same solid as the cover (Andrea, 21 Dec: «come se non fossero anche loro degli
 * elementi 3D»). It is placed over the cover as it is laid out, before any turn, and then given the cover's
 * own turn (arrival, breathing, the right stick), perspective included, around the cover's own hinge: the two
 * lean together. Everything is one transform, so it moves by fractions of a pixel instead of whole ones.
 */
function FloatingTag({ text, anchor }: { text: string; anchor: RefObject<HTMLElement | null> }) {
  const balloon = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotion();
  const [below, setBelow] = useState(false);
  const belowNow = useRef(false);
  // Follows the cover every frame while shown: grids scroll smoothly and covers grow on focus.
  useLayoutEffect(() => {
    let frame = 0;
    let looked = 0;
    let arrow = "", width = "";
    const box = anchor.current;
    const bounds = box ? limits(box) : { top: 0, bottom: window.innerHeight };
    const turning = box ? getComputedStyle(box) : undefined;
    const step = (now = 0) => {
      const cover = anchor.current;
      const host = cover?.parentElement;
      const element = balloon.current;
      // Under a page or a menu it isn't seen: it only looks, now and then, whether the cover is back.
      const resting = element?.dataset.covered !== undefined && now - looked < 100;
      if (!resting && cover && host && element && host.offsetWidth) {
        // The tile around the picture grows and slides but never turns: from it, where the picture lies flat.
        const tile = host.getBoundingClientRect();
        const scale = tile.width / host.offsetWidth;
        const rect = { left: tile.left + cover.offsetLeft * scale, top: tile.top + cover.offsetTop * scale,
          width: cover.offsetWidth * scale, height: cover.offsetHeight * scale };
        const bottom = rect.top + rect.height;
        const w = element.offsetWidth;
        const h = element.offsetHeight;
        const gap = Math.max(6, rect.width * .045);
        const roomAbove = rect.top - bounds.top;
        const roomBelow = bounds.bottom - bottom;
        const next = roomAbove < h + gap + EDGE && roomBelow > roomAbove;
        if (next !== belowNow.current) { belowNow.current = next; setBelow(next); }
        const center = rect.left + rect.width / 2;
        const left = Math.min(Math.max(center - w / 2, EDGE), window.innerWidth - w - EDGE);
        const top = next ? bottom + gap : rect.top - gap - h;
        // The breath is a `scale` of its own, the turns a `transform`.
        const breath = Number.parseFloat(turning?.scale ?? "") || 1;
        const turn = turning?.transform;
        const place = new DOMMatrix();
        if (breath !== 1 || (turn && turn !== "none")) {
          // The cover's hinge: the middle of its lower edge (transform-origin in styles.css).
          place.translateSelf(center, bottom).scale3dSelf(scale * breath).multiplySelf(new DOMMatrix(turn === "none" ? "" : turn))
            .scale3dSelf(1 / scale).translateSelf(left - center, top - bottom);
        } else place.translateSelf(left, top);
        element.style.transform = place.toString();
        const pointer = `${Math.min(Math.max(center - left, 18), w - 18).toFixed(1)}px`;
        if (pointer !== arrow) element.style.setProperty("--tag-arrow", arrow = pointer);
        // At most three quarters again as wide as the cover; longer tags slide (TagText).
        const most = `${Math.round(Math.max(rect.width * 1.75, 150))}px`;
        if (most !== width) element.style.maxWidth = width = most;
        // Hidden while something covers the game (a menu, a page) or it is out of view. A few looks a second:
        // each one makes the engine search the whole page.
        if (now - looked > 100 || !looked) {
          looked = now || 1;
          const middle = document.elementFromPoint(center, rect.top + rect.height / 2);
          if (middle && cover.contains(middle)) delete element.dataset.covered;
          else element.dataset.covered = "";
        }
      }
      frame = requestAnimationFrame(step);
    };
    step();
    return () => cancelAnimationFrame(frame);
  }, [anchor]);
  const rise = reduced ? 0 : below ? -5 : 5;
  return <div ref={balloon} className="cover-tag-place">
    <motion.div className={`cover-tag is-floating${below ? " is-below" : ""}`} role="tooltip"
      initial={{ opacity: 0, y: rise }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: rise / 2 }}
      transition={{ duration: reduced ? 0 : .2, ease: [.16, 1, .3, 1] }}>
      <TagText text={text} />
    </motion.div>
  </div>;
}

/** One line; a tag longer than the balloon slides along and back, resting at each end. */
export function TagText({ text }: { text: string }) {
  const box = useRef<HTMLSpanElement>(null);
  const line = useRef<HTMLSpanElement>(null);
  const [long, setLong] = useState(false);
  useLayoutEffect(() => {
    const outer = box.current;
    const inner = line.current;
    if (!outer || !inner) return;
    let animation: Animation | undefined;
    let edges: Animation | undefined;
    let shift = -1;
    const measure = () => {
      const overflow = Math.ceil(inner.scrollWidth - outer.clientWidth);
      if (overflow === shift) return;
      shift = overflow;
      animation?.cancel();
      edges?.cancel();
      animation = edges = undefined;
      setLong(overflow > 1);
      if (overflow <= 1) return;
      const travel = Math.max(1200, overflow / 42 * 1000);
      const rest = 1400;
      const total = 2 * (travel + rest);
      animation = inner.animate([
        { transform: "translateX(0)", offset: 0 },
        { transform: "translateX(0)", offset: rest / total, easing: "ease-in-out" },
        { transform: `translateX(${-overflow}px)`, offset: (rest + travel) / total },
        { transform: `translateX(${-overflow}px)`, offset: (2 * rest + travel) / total, easing: "ease-in-out" },
        { transform: "translateX(0)", offset: 1 },
      ], { duration: total, iterations: Infinity });
      // The text fades only at an edge it goes on past: at rest, its first and its last letter are whole.
      const at = (time: number) => time / total;
      const turn = Math.min(280, travel / 3);
      const [none, soft] = ["0rem", ".7rem"];
      edges = outer.animate([
        { "--tag-fade-start": none, "--tag-fade-end": soft, offset: 0 },
        { "--tag-fade-start": none, "--tag-fade-end": soft, offset: at(rest) },
        { "--tag-fade-start": soft, "--tag-fade-end": soft, offset: at(rest + turn) },
        { "--tag-fade-start": soft, "--tag-fade-end": soft, offset: at(rest + travel - turn) },
        { "--tag-fade-start": soft, "--tag-fade-end": none, offset: at(rest + travel) },
        { "--tag-fade-start": soft, "--tag-fade-end": none, offset: at(2 * rest + travel) },
        { "--tag-fade-start": soft, "--tag-fade-end": soft, offset: at(2 * rest + travel + turn) },
        { "--tag-fade-start": soft, "--tag-fade-end": soft, offset: at(total - turn) },
        { "--tag-fade-start": none, "--tag-fade-end": soft, offset: 1 },
      ], { duration: total, iterations: Infinity });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(outer);
    observer.observe(inner);
    return () => { observer.disconnect(); animation?.cancel(); edges?.cancel(); };
  }, [text]);
  return <span ref={box} className={`cover-tag-text${long ? " is-long" : ""}`}><span ref={line}>{text}</span></span>;
}

/**
 * Beside the «Tag» field in Properties: the game's own cover with its balloon, and what the tag is for.
 * Drawn on the top layer next to the field, on the side with room.
 */
export function TagPreview({ game, text, anchor, shown }: { game: Game; text: string; anchor: RefObject<HTMLElement | null>; shown: boolean }) {
  return createPortal(<AnimatePresence>{shown && <TagPreviewPanel key="preview" game={game} text={text} anchor={anchor} />}</AnimatePresence>, layer());
}

function TagPreviewPanel({ game, text, anchor }: { game: Game; text: string; anchor: RefObject<HTMLElement | null> }) {
  const panel = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotion();
  const [side, setSide] = useState<"right" | "left">("right");
  useLayoutEffect(() => {
    let frame = 0;
    let current = side;
    const step = () => {
      const field = anchor.current;
      const element = panel.current;
      if (field && element) {
        const rect = field.getBoundingClientRect();
        const w = element.offsetWidth;
        const h = element.offsetHeight;
        const gap = Math.max(12, window.innerWidth * .012);
        const right = rect.right + gap + w <= window.innerWidth - EDGE;
        const next = right ? "right" : "left";
        if (next !== current) { current = next; setSide(next); }
        const left = right ? rect.right + gap : Math.max(EDGE, rect.left - gap - w);
        const top = Math.min(Math.max(rect.top + rect.height / 2 - h / 2, EDGE), window.innerHeight - h - EDGE);
        element.style.left = `${left}px`;
        element.style.top = `${top}px`;
      }
      frame = requestAnimationFrame(step);
    };
    step();
    return () => cancelAnimationFrame(frame);
  }, [anchor]);
  // The shape the game's tile has in the library: square when Settings says so, a console's own box, or the usual portrait.
  const square = useStore((state) => isGame(game) && state.settings?.aster?.gameCoverShape === "square");
  const aspects = useEmulationCoverAspects(!square && !!game.emulationPlatform);
  // A console's box takes the shape of its own picture, so nothing of it is cut or stretched, whether or not
  // that console's covers have been measured yet.
  const [box, setBox] = useState<number>();
  const aspect = square ? 1 : game.emulationPlatform ? box ?? consoleAspect(aspects, game.emulationPlatform) : PORTRAIT_ASPECT;
  const sources = game.emulationPlatform ? emulationCoverSources(game, square) : pcCoverSources(game, square);
  const shift = reduced ? 0 : side === "right" ? -8 : 8;
  const sample = text.trim();
  return <motion.div ref={panel} className={`cover-tag-preview is-${side}`} aria-hidden="true"
    initial={{ opacity: 0, x: shift }} animate={{ opacity: 1, x: 0 }} exit={{ opacity: 0, x: shift / 2 }}
    transition={{ duration: reduced ? 0 : .2, ease: [.16, 1, .3, 1] }}>
    <div className="cover-tag-preview-stage">
      <div className={`cover-tag${sample ? "" : " is-sample"}`}><TagText text={sample || t("Your note")} /></div>
      <div className={"cover-tag-preview-cover" + (game.emulationPlatform ? " is-fitted" : "")} style={{ aspectRatio: String(aspect) }}>
        <Img srcs={sources} className="cover-img" fallback={<CoverPlaceholder game={game} />}
          onLoad={(_, { width, height }) => { if (width && height) setBox(Math.min(2.5, Math.max(.4, width / height))); }} />
      </div>
    </div>
    <p className="cover-tag-preview-text">{t("Shown above the cover when you select the game. Use it to tell versions apart or leave a note.")}</p>
  </motion.div>;
}
