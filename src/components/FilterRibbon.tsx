import { type CSSProperties, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { dispatch, isFastNavigation } from "../input";
import { animateFromTimeline } from "../motion";
import { Glyph, type Button } from "./Glyph";
import { HintGlyphButton } from "./Hints";
import { observeSectionLabels } from "./sectionLabelFade";
import "./filter-ribbon.css";

/** `logoOnly`: the icon is a logo that names the tab by itself (the Emulation library's consoles, Andrea E11);
 *  the name stays for screen readers only. */
type Entry<T extends string> = { id: T; label: string; count?: number; icon?: ReactNode; logoOnly?: boolean };

// The last tab rests at the inner edge of the row's padding, never in it: the padding is the room
// kept for the focus glow, and at the ends of the row it sits right against the L1/R1 hints.
function naturalScrollEnd(list: HTMLElement, right: number) {
  const last = list.querySelector<HTMLElement>(".filter:not(.is-gone):last-child");
  const inner = right - (parseFloat(getComputedStyle(list).paddingInlineEnd) || 0);
  return last ? Math.max(0, last.getBoundingClientRect().right - inner + list.scrollLeft) : 0;
}

export type FilterRibbonProps<T extends string> = {
  items: readonly Entry<T>[];
  value: T;
  label: string;
  onSelect?: (id: T) => void;
  focused?: T;
  buttons?: [Button, Button];
  idPrefix?: string;
  widgetControlPrefix?: string;
  controls?: string;
  showAll?: boolean;
  onFocusTab?: (id: T) => void;
  tabData?: (id: T) => Record<`data-${string}`, string | undefined>;
  placement?: "topbar";
  appearance?: "text";
};

export function FilterRibbon<T extends string>({ items, value, label, onSelect, focused, buttons = ["lt", "rt"],
  idPrefix, widgetControlPrefix, controls, showAll = false, onFocusTab, tabData, placement, appearance }: FilterRibbonProps<T>) {
  const track = useRef<HTMLDivElement>(null);
  const inTopBar = placement === "topbar";
  const current = Math.max(0, items.findIndex((item) => item.id === value));
  const [overflowing, setOverflowing] = useState(false);
  // Collections changed in quick succession: each move is a short glide
  // that ends before the next one, so the selected one never trails behind its place or off screen.
  const changedAt = useRef({ value, at: -Infinity, quick: false });
  if (changedAt.current.value !== value) {
    const now = performance.now();
    changedAt.current = { value, at: now, quick: now - changedAt.current.at < 320 || isFastNavigation() };
  }
  // One movement per change, and no layout in it: the row takes its final layout at once (so it rests
  // exactly where the CSS puts it) and every piece — icon, name, count — is drawn from where and how
  // big it was on screen, then glides to its place with a transform, all on one curve and duration.
  // A press mid-move starts again from what is on screen at that moment.
  const move = changedAt.current.quick ? 110 : 200;
  const pace = { "--filter-move": `${move}ms` } as CSSProperties;
  const moves = useRef<Animation[]>([]);
  const drawn = useRef<Map<HTMLElement, { box: DOMRect; gone: boolean }> | undefined>(undefined);
  const drawnFor = useRef(value);
  if (drawnFor.current !== value) {
    drawnFor.current = value;
    const pieces = track.current?.querySelectorAll<HTMLElement>(".filter > *");
    drawn.current = pieces && new Map(Array.from(pieces, (piece) =>
      [piece, { box: piece.getBoundingClientRect(), gone: piece.parentElement!.classList.contains("is-gone") }]));
  }
  const contentKey = items.map(({ id, label, count }) => `${id}:${label}:${count ?? ""}`).join("|");
  useLayoutEffect(() => {
    if (inTopBar && track.current) return observeSectionLabels(track.current);
  }, [contentKey, inTopBar]);
  // Set when the mouse wheel has moved the row away from where the selection put it.
  const wheeled = useRef(false);
  const reveal = () => {
    const list = track.current;
    const item = list?.querySelector<HTMLElement>(".is-focused") ?? list?.querySelector<HTMLElement>(".is-active");
    // A row that follows its selection by layout never scrolls by itself: after the wheel it goes back to its start.
    if (list && !showAll && !inTopBar && wheeled.current) list.scrollLeft = 0;
    wheeled.current = false;
    if (!list || !item || !showAll && !inTopBar) return;
    // Child transforms can temporarily increase scrollWidth without moving the layout boxes.
    const viewport = list.getBoundingClientRect();
    const tab = item.getBoundingClientRect();
    const limit = naturalScrollEnd(list, viewport.right);
    const current = Math.min(list.scrollLeft, limit);
    const style = getComputedStyle(list);
    const room = Math.max(0, viewport.width - tab.width);
    const startInset = Math.min(room / 2, parseFloat(style.scrollPaddingInlineStart) || 0);
    const endInset = Math.min(room - startInset, parseFloat(style.scrollPaddingInlineEnd) || 0);
    const left = tab.left - viewport.left + list.scrollLeft - startInset;
    const right = tab.right - viewport.right + list.scrollLeft + endInset;
    const target = Math.min(left, Math.max(current, right));
    list.scrollLeft = Math.max(0, Math.min(target, limit));
  };
  const measure = () => {
    const list = track.current;
    if (!list) return;
    list.style.setProperty("--filter-gap", getComputedStyle(list).columnGap);
    if (inTopBar) {
      const limit = naturalScrollEnd(list, list.getBoundingClientRect().right);
      if (list.scrollLeft > limit) list.scrollLeft = limit;
      list.toggleAttribute("data-before", list.scrollLeft > 1);
      list.toggleAttribute("data-after", limit - list.scrollLeft > 1);
      return;
    }
    const width = Array.from(list.querySelectorAll<HTMLElement>(".filter"))
      .filter((item) => getComputedStyle(item).position !== "absolute")
      .reduce((right, item) => Math.max(right, item.offsetLeft + item.offsetWidth), 0);
    setOverflowing(width - list.scrollLeft > list.clientWidth + 2);
  };
  useLayoutEffect(() => {
    const from = drawn.current;
    drawn.current = undefined;
    const list = track.current;
    if (!list || !from) return;
    moves.current.forEach((animation) => animation.cancel());
    moves.current = [];
    // The row's own scroll (where every collection is shown) is part of the same movement.
    reveal();
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const easing = getComputedStyle(list).getPropertyValue("--ui-ease-standard").trim() || "ease-out";
    const pieces = [];
    for (const [piece, { box: was, gone }] of from) {
      if (!piece.isConnected) continue;
      const now = piece.getBoundingClientRect();
      const x = inTopBar ? was.left + (was.width - now.width) / 2 - now.left : was.left - now.left;
      // One that is out of the row isn't on its baseline: it leaves and comes back level.
      const leaving = piece.parentElement!.classList.contains("is-gone");
      const y = inTopBar || gone ? 0 : was.top - now.top;
      const wide = was.width > .5 && now.width > .5 ? was.width / now.width : 1;
      const tall = was.height > .5 && now.height > .5 ? was.height / now.height : 1;
      if (Math.abs(x) < .25 && Math.abs(y) < .25 && Math.abs(wide - 1) < .005 && Math.abs(tall - 1) < .005) continue;
      const fromPosition = inTopBar ? `translateX(${x}px)` : `translate(${x}px, ${y}px)`;
      pieces.push({ piece, from: `${fromPosition} scale(${wide}, ${tall})`, to: !inTopBar && leaving ? `translateY(${y}px)` : "none" });
    }
    for (const { piece, from, to } of pieces) {
      moves.current.push(animateFromTimeline(piece, [{ transform: from }, { transform: to }], { duration: move, easing }));
    }
  }, [inTopBar, value]);
  useEffect(() => {
    const list = track.current;
    if (!list) return;
    const resize = new ResizeObserver(() => { measure(); reveal(); });
    resize.observe(list);
    list.querySelectorAll(".filter").forEach((child) => resize.observe(child));
    measure();
    return () => resize.disconnect();
  }, [contentKey, value, showAll, placement]);
  useEffect(reveal, [focused, value, showAll, placement]);
  // The mouse wheel moves a row that is wider than its place, down towards the end and up towards the
  // start. A row that fits, or one already at that end, leaves the wheel to the page behind it.
  useEffect(() => {
    const list = track.current;
    if (!list) return;
    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey || !event.deltaY) return;
      const limit = naturalScrollEnd(list, list.getBoundingClientRect().right);
      if (limit <= 1) return;
      const step = event.deltaMode === 1 ? event.deltaY * 40 : event.deltaMode === 2 ? event.deltaY * list.clientWidth : event.deltaY;
      const from = list.scrollLeft;
      const to = Math.max(0, Math.min(from + step, limit));
      if (Math.abs(to - from) < .5) return;
      list.scrollLeft = to;
      if (Math.abs(list.scrollLeft - from) < .5) return;
      wheeled.current = true;
      event.preventDefault();
      event.stopPropagation();
    };
    list.addEventListener("wheel", wheel, { passive: false });
    return () => list.removeEventListener("wheel", wheel);
  }, []);

  const shoulder = (index: 0 | 1) => {
    const button = buttons[index];
    if (button !== "lb" && button !== "rb" && button !== "lt" && button !== "rt") return <Glyph b={button} />;
    return <HintGlyphButton button={button} label={label + (index === 0 ? " ←" : " →")} onActivate={() => dispatch(button)} />;
  };

  return <nav className="filter-rail" data-appearance={appearance} aria-label={label}>
    <span>{shoulder(0)}</span>
    <div className={`filter-track${overflowing ? " is-overflowing" : ""}`} role="tablist" aria-label={label} ref={track} onScroll={measure} style={pace}>
      {items.map((item, index) => {
        // Collections before the previous one wait just left of the row instead of being unmounted,
        // so they leave and come back with the row's own movement.
        const gone = !showAll && index < current - 1;
        const selected = index === current;
        const className = `filter${selected ? " is-active" : index < current ? " is-prev" : ""}${gone ? " is-gone" : ""}${focused === item.id ? " is-focused" : ""}`;
        return <button {...tabData?.(item.id)} key={item.id} type="button" className={className} role="tab" aria-selected={selected} data-guide-target={"filter-" + item.id}
          id={idPrefix ? `${idPrefix}-${item.id}` : undefined} aria-controls={selected ? controls : undefined} aria-hidden={gone || undefined} tabIndex={gone ? -1 : undefined}
          onClick={() => onSelect?.(item.id)} onFocus={() => onFocusTab?.(item.id)} data-filter-tab={item.id}
          data-cc-widget-control={widgetControlPrefix && widgetControlPrefix + item.id}>
          {item.icon}<span data-section-label={inTopBar || undefined} className={item.logoOnly && item.icon ? "filter-label-hidden" : undefined}>{item.label}</span>
          {item.count != null && <span className="filter-count" aria-hidden={!selected || undefined}>{item.count}</span>}
        </button>;
      })}
    </div>
    <span className="filter-rail-end">{shoulder(1)}</span>
  </nav>;
}
