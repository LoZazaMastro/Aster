import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { SyntheticEvent } from "react";
import { navigationScrollBehavior } from "./input";
import { railSpring } from "./motion";

export function topActionScroll(viewport: RefObject<HTMLElement | null>) {
  const reveal = (event: SyntheticEvent<HTMLElement>) => {
    if (document.documentElement.hasAttribute("data-pointer-navigation")) return;
    if ((event.target as Element).closest("button, [role=button], input, select, a[href]") && viewport.current?.scrollTop) {
      viewport.current.scrollTo({ top: 0, behavior: "smooth" });
    }
  };
  return { "data-top-action-scroll": "", onFocusCapture: reveal };
}

/** Include a visible but unfocused window when a live game owns the foreground. */
export function usePageHidden(includeUnfocused = false) {
  const [hidden, setHidden] = useState(document.hidden || (includeUnfocused && !document.hasFocus()));
  useEffect(() => {
    const update = () => setHidden(document.hidden || (includeUnfocused && !document.hasFocus()));
    update();
    document.addEventListener("visibilitychange", update);
    if (includeUnfocused) {
      window.addEventListener("focus", update);
      window.addEventListener("blur", update);
    }
    return () => {
      document.removeEventListener("visibilitychange", update);
      if (includeUnfocused) {
        window.removeEventListener("focus", update);
        window.removeEventListener("blur", update);
      }
    };
  }, [includeUnfocused]);
  return hidden;
}

/**
 * Keeps the `.is-focused` descendant of the scroll container `ref` in view whenever
 * `dep` changes. Scrolls only that container: `scrollIntoView` would also scroll every
 * ancestor, including the fixed shell.
 */
const FOCUSABLE = "button:not(:disabled), input:not(:disabled), select, textarea, a[href], [tabindex]:not([tabindex='-1'])";

/** Whether `el` sits on the first or the last row of focusable controls inside `box`. */
function verticalEdge(box: HTMLElement, rect: DOMRect): "top" | "bottom" | null {
  let first = Infinity;
  let last = -Infinity;
  for (const node of box.querySelectorAll<HTMLElement>(FOCUSABLE)) {
    const r = node.getBoundingClientRect();
    if (!r.width || !r.height) continue;
    first = Math.min(first, r.top);
    last = Math.max(last, r.bottom);
  }
  if (!Number.isFinite(first)) return null;
  const tolerance = Math.max(4, rect.height * 0.25);
  if (rect.top <= first + tolerance) return "top";
  if (rect.bottom >= last - tolerance) return "bottom";
  return null;
}

export function useScrollFocus(
  ref: RefObject<HTMLElement | null>,
  dep: unknown,
  { axis = "y", align = "nearest", enabled = true, retarget = false, page }: {
    axis?: "x" | "y"; align?: "center" | "nearest" | "start"; enabled?: boolean; retarget?: boolean;
    /** What the box shows. The first selection of another page is simply there: only moving within a page scrolls. */
    page?: unknown;
  } = {},
) {
  const lastPage = useRef(page);
  const lastBox = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    if (!enabled || axis !== "y" || !retarget) return;
    const box = ref.current;
    return () => { if (box) stopGridScroll(box); };
  }, [ref, axis, enabled, retarget]);
  // Before paint: the frame that first shows the new focus is also the first frame of the move.
  useLayoutEffect(() => {
    const box = ref.current;
    if (!enabled || document.documentElement.hasAttribute("data-pointer-navigation")) {
      if (box && axis === "y" && retarget) stopGridScroll(box);
      return;
    }
    const el = box?.querySelector<HTMLElement>(".is-focused");
    if (!box || !el) return;
    const arrived = lastPage.current !== page;
    lastPage.current = page;
    const tracking = axis === "y" && retarget;
    const reduced = arrived || matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (axis === "y" && el.closest("[data-top-action-scroll]") && el.closest(".setup-scroll-viewport") === box) {
      if (tracking) scrollGridTo(box, 0, navigationScrollBehavior(reduced));
      else if (box.scrollTop) box.scrollTo({ top: 0, behavior: arrived ? "instant" : "smooth" });
      return;
    }
    const firstAlignment = lastBox.current !== box;
    lastBox.current = box;
    const b = box.getBoundingClientRect();
    const e = el.getBoundingClientRect();
    // The first row of a page brings the page to its very top, and the last row to its very
    // bottom, so a header, a hero or the content after the last row is never left cut off.
    if (axis === "y" && box.scrollHeight > box.clientHeight + 1) {
      const edge = verticalEdge(box, e);
      if (edge) {
        const top = edge === "top" ? 0 : box.scrollHeight - box.clientHeight;
        if (tracking) scrollGridTo(box, top, navigationScrollBehavior(reduced));
        else if (Math.abs(box.scrollTop - top) > 1) box.scrollTo({ top, behavior: navigationScrollBehavior(reduced, axis) });
        return;
      }
    }
    // The focused tile is usually scaled up (and may still be animating): measure it as laid
    // out, without its transform, so every move lands on the same position and never corrects
    // itself a few pixels later.
    const layoutSize = axis === "y" ? el.offsetHeight : el.offsetWidth;
    const shownSize = axis === "y" ? e.height : e.width;
    const shownStart = axis === "y" ? e.top : e.left;
    const [start, size] = layoutSize > 0 ? [shownStart + (shownSize - layoutSize) / 2, layoutSize] : [shownStart, shownSize];
    const [boxStart, boxSize, scroll] = axis === "y" ? [b.top, b.height, box.scrollTop] : [b.left, b.width, box.scrollLeft];
    const projected = tracking ? scrollGridTarget(box) : scroll;
    const offset = start - boxStart + scroll - projected;
    const pad = boxSize * 0.18;
    let target: number | null = null;
    if (align === "start") {
      const styles = getComputedStyle(box);
      const inset = Number.parseFloat(axis === "x" ? styles.scrollPaddingLeft : styles.scrollPaddingTop) || 0;
      target = projected + offset - inset;
    } else if (align === "center") target = projected + offset - (boxSize - size) / 2;
    else if (offset < pad) target = projected + offset - pad;
    else if (offset + size > boxSize - pad) target = projected + offset + size - boxSize + pad;
    if (target === null) return;
    const behavior = reduced || (align === "start" && firstAlignment) ? "instant"
      : navigationScrollBehavior(reduced, axis);
    if (tracking) return scrollGridTo(box, target, behavior);
    // Scroll-only rails keep their native pointer behavior and retarget during single presses.
    if (axis === "x" && behavior === "smooth" && getComputedStyle(box).scrollSnapType === "none") {
      return glideScroll(box, target);
    }
    stopGlide(box);
    box.scrollTo({ [axis === "y" ? "top" : "left"]: Math.max(0, target), behavior });
  }, [ref, dep, axis, align, enabled, retarget, page]);
}

type ScrollAxis = "x" | "y";
const glides = new WeakMap<HTMLElement, { axis: ScrollAxis; target: number; position: number; velocity: number; written: number; frame: number; at: number }>();

function stopGlide(box: HTMLElement) {
  const glide = glides.get(box);
  if (glide) cancelAnimationFrame(glide.frame);
  glides.delete(box);
}

export function stopGridScroll(box: HTMLElement) {
  if (glides.get(box)?.axis === "y") stopGlide(box);
}

export function scrollGridTarget(box: HTMLElement) {
  const glide = glides.get(box);
  return glide?.axis === "y" && Math.abs(glide.written - box.scrollTop) <= 2 ? glide.target : box.scrollTop;
}

export function scrollGridTo(box: HTMLElement, top: number, behavior: ScrollBehavior) {
  if (behavior === "smooth") return glideScroll(box, top, "y");
  stopGlide(box);
  box.scrollTo({ top, behavior: "instant" });
}

function glideScroll(box: HTMLElement, wanted: number, axis: ScrollAxis = "x") {
  const positionOf = () => axis === "x" ? box.scrollLeft : box.scrollTop;
  const extent = axis === "x" ? box.scrollWidth - box.clientWidth : box.scrollHeight - box.clientHeight;
  const target = Math.max(0, Math.min(wanted, extent));
  let glide = glides.get(box);
  // Someone else moved the row (a wheel, a touch, a jump): start from where it is now.
  if (glide && (glide.axis !== axis || Math.abs(positionOf() - glide.written) > 2)) {
    stopGlide(box);
    glide = undefined;
  }
  if (glide) {
    glide.target = target;
    return;
  }
  const position = positionOf();
  if (Math.abs(position - target) < 0.5) return;
  const started = performance.now();
  const fresh = { axis, target, position, velocity: 0, written: position, frame: 0, at: started };
  glides.set(box, fresh);
  const step = (now: number) => {
    if (glides.get(box) !== fresh) return;
    if (!box.isConnected || Math.abs(positionOf() - fresh.written) > 2) {
      glides.delete(box);
      return;
    }
    // A long paint or decode must not be paid back in a single jump at the next frame.
    let left = Math.min(0.024, Math.max(0, (now - fresh.at) / 1000));
    fresh.at = now;
    const { stiffness, damping, mass } = railSpring;
    while (left > 0) {
      const dt = Math.min(left, 1 / 240);
      left -= dt;
      const force = -stiffness * (fresh.position - fresh.target) - damping * fresh.velocity;
      fresh.velocity += (force / mass) * dt;
      fresh.position += fresh.velocity * dt;
    }
    const done = Math.abs(fresh.position - fresh.target) < 0.5 && Math.abs(fresh.velocity) < 8;
    if (done) fresh.position = fresh.target;
    if (axis === "x") box.scrollLeft = fresh.position;
    else box.scrollTo({ top: fresh.position, behavior: "instant" });
    fresh.written = positionOf();
    if (done) glides.delete(box);
    else fresh.frame = requestAnimationFrame(step);
  };
  fresh.frame = requestAnimationFrame(step);
}

/** Columns of the CSS grid `ref`, so up/down moves straight. */
export function useGridColumns(ref: RefObject<HTMLElement | null>, grid?: unknown) {
  const [cols, setCols] = useState(7);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () => {
      // "none" while the tab it's on is hidden.
      const tracks = getComputedStyle(el).gridTemplateColumns.split(" ").filter((t) => t && t !== "none").length;
      if (tracks) setCols(tracks);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [ref, grid]);
  return cols;
}

/**
 * How many of `total` grid items to render: rows down to a little past the focused one, and
 * more as `end` (a marker after the grid) scrolls into view by touch. A catalog of hundreds of
 * covers then costs what one screenful does. Starts over when `reset` changes.
 */
export function useWindow(total: number, focus: number, cols: number, reset: unknown, end: RefObject<HTMLElement | null>) {
  const first = cols * 6;
  const [count, setCount] = useState(first);
  useEffect(() => setCount(first), [reset, first]);
  const wanted = (Math.floor(focus / cols) + 4) * cols;
  useEffect(() => {
    if (wanted > count) setCount(wanted);
  }, [wanted, count]);
  useEffect(() => {
    const el = end.current;
    if (!el) return;
    const io = new IntersectionObserver((e) => e[0].isIntersecting && setCount((c) => c + cols * 4), { rootMargin: "800px" });
    io.observe(el);
    return () => io.disconnect();
  }, [end, cols]);
  return Math.min(total, Math.max(count, wanted));
}

/** Whether a box's content is wider than the box, which is what a fade at its edge is for. */
export function useOverflowing(box: RefObject<HTMLElement | null>, content: unknown) {
  const [over, setOver] = useState(false);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const check = () => setOver(el.scrollWidth > el.clientWidth + 1);
    check();
    const seen = new ResizeObserver(check);
    seen.observe(el);
    // Items are still animating into place right after a change.
    const settled = setTimeout(check, 500);
    return () => {
      seen.disconnect();
      clearTimeout(settled);
    };
  }, [box, content]);
  return over;
}

/** A function that keeps its identity and runs the latest version, so it doesn't undo a child's memo. */
export function useHandler<A extends unknown[], R>(fn: (...args: A) => R) {
  const latest = useRef(fn);
  latest.current = fn;
  return useCallback((...args: A) => latest.current(...args), []);
}
