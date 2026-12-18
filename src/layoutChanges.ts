import { useLayoutEffect, useRef, type RefObject } from "react";

/**
 * Data that arrives or changes in a row (stats, the eyebrow's tags, a page's blocks) never pops:
 * a new item fades in at its place while the ones already there slide aside, an item whose value
 * changes cross-fades from the old value to the new one, and one that goes fades out where it was.
 *
 * Positions are read from offsetLeft/offsetTop, which transforms don't change, and the slides are
 * added on top of whatever else moves the item (composite "add"), so they compose with a shared
 * movement already running on the same element.
 */

interface Seen {
  x: number;
  y: number;
  text: string;
  ghost: HTMLElement;
  /** The element before it in the row, if any: kept for sibling selectors (separators). */
  first: boolean;
  /** Its separator line (a stat's box-shadow) and the room left for it. */
  shadow: string;
  padding: string;
}

export interface LayoutChangeOptions {
  /** Off: positions are still recorded, nothing animates (a live progress, for one). */
  enabled?: boolean;
  /** No slides with reduced motion: items move at once, fades stay (never a cut). */
  reduced?: boolean | null;
  /** New items fade in (off where the items have their own entrance). */
  fadeNew?: boolean;
  /** Changed values cross-fade. */
  crossfade?: boolean;
  /** Milliseconds before the n-th new item of this change fades in. */
  enterDelay?: (n: number) => number;
  /** What identifies an item across changes; by default its label or its text. */
  key?: (el: HTMLElement) => string;
}

const EASE = "cubic-bezier(.2,.8,.2,1)";
const SLIDE = 460;
const FADE = 380;
export const GHOST = "data-layout-ghost";

const textKey = (el: HTMLElement) =>
  el.dataset.layoutKey ?? el.querySelector(".stat-label")?.textContent ?? el.textContent ?? "";

/** A shadow list made see-through, to fade a line in or out. */
export const unseen = (shadow?: string) => !shadow || shadow === "none" ? "none" : shadow.replace(/rgba?\([^)]*\)|#[0-9a-f]{3,8}\b/gi, "transparent");

function position(el: HTMLElement, box: HTMLElement) {
  return el.offsetParent === box ? [el.offsetLeft, el.offsetTop] : [el.offsetLeft - box.offsetLeft, el.offsetTop - box.offsetTop];
}

function items(box: HTMLElement) {
  return [...box.children].filter((el): el is HTMLElement => el instanceof HTMLElement && !el.hasAttribute(GHOST));
}

/** What an item looked like, faded out where it was. */
function fadeGhost(box: HTMLElement, old: Seen) {
  if (getComputedStyle(box).position === "static") box.style.position = "relative";
  const wrap = document.createElement("div");
  wrap.setAttribute(GHOST, "");
  wrap.setAttribute("aria-hidden", "true");
  const [left, top] = [old.x - box.clientLeft, old.y - box.clientTop];
  wrap.style.cssText = `position:absolute;left:${left}px;top:${top}px;display:flex;margin:0;padding:0;pointer-events:none;`;
  // Sibling selectors (a stat's separator, a tag's dot) see what the item saw in the row.
  if (!old.first) {
    const before = old.ghost.cloneNode(false) as HTMLElement;
    before.style.display = "none";
    wrap.append(before);
  }
  wrap.append(old.ghost);
  box.append(wrap);
  wrap.animate([{ opacity: 1 }, { opacity: 0 }], { duration: FADE, easing: "ease-out", fill: "forwards" }).finished
    .then(() => wrap.remove(), () => wrap.remove());
}

export function useLayoutChanges(ref: RefObject<HTMLElement | null>, options: LayoutChangeOptions = {}) {
  const seen = useRef<{ box: HTMLElement; entries: Map<string, Seen> } | null>(null);
  const opts = useRef(options);
  opts.current = options;
  useLayoutEffect(() => {
    const box = ref.current;
    if (!box) {
      seen.current = null;
      return;
    }
    const { enabled = true, reduced, fadeNew = true, crossfade = true, enterDelay, key: keyOf = textKey } = opts.current;
    const before = seen.current?.box === box ? seen.current.entries : null;
    const now = new Map<string, Seen>();
    const list = items(box);
    let added = 0;
    list.forEach((el, n) => {
      let key = keyOf(el);
      while (now.has(key)) key += "\u0000";
      const [x, y] = position(el, box);
      const text = el.textContent ?? "";
      const style = getComputedStyle(el);
      const shadow = style.boxShadow, padding = style.paddingLeft;
      now.set(key, { x, y, text, ghost: el.cloneNode(true) as HTMLElement, first: n === 0, shadow, padding });
      if (!before || !enabled) return;
      const old = before.get(key);
      if (!old || (crossfade && old.text !== text)) {
        if (old) fadeGhost(box, old);
        if (fadeNew || old) {
          el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: FADE, delay: old ? 0 : enterDelay?.(added) ?? 0, easing: "ease-out", fill: "backwards" });
        }
        if (!old) added++;
        return;
      }
      // Now first in its row, or no longer: its separator fades and the room for it eases, never a cut.
      if (old.shadow !== shadow || old.padding !== padding) {
        const line = (value: string, other: string) => value === "none" ? unseen(other) : value;
        const from = { boxShadow: line(old.shadow, shadow) };
        const to = { boxShadow: line(shadow, old.shadow) };
        const frames = reduced ? [from, to] : [{ ...from, paddingLeft: old.padding }, { ...to, paddingLeft: padding }];
        el.animate(frames, { duration: reduced ? FADE : SLIDE, easing: EASE });
      }
      const dx = old.x - x, dy = old.y - y;
      if (!reduced && (Math.abs(dx) > 0.5 || Math.abs(dy) > 0.5)) {
        el.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: "translate(0px, 0px)" }], { duration: SLIDE, easing: EASE, composite: "add" });
      }
    });
    if (before && enabled) {
      for (const [key, old] of before) if (!now.has(key)) fadeGhost(box, old);
    }
    seen.current = { box, entries: now };
  });
}
