import { useEffect, useRef, type RefObject } from "react";
import { scrollGridTarget, scrollGridTo } from "./hooks";
import { navigationScrollBehavior } from "./input";

/** A page made of category rows: the Spotify Home and the Music Home share one movement. */
const ROW = ".spotify-section, .music-bp-group";
const RAIL = ".gp-rail";

/**
 * Brings the selection into view one row at a time. Moving along a shelf never moves the page:
 * the page only scrolls when the selection reaches another row, and then it shows that whole
 * row from its title (at the viewport's scroll padding). The first row brings the page to its
 * top and the last to its bottom (as far as its title allows); a control above the rows (the player) brings it to its top.
 * Coming to another `page` never scrolls: its selection is simply there.
 * `items` names the selectable things of the page, to know its first and last row.
 */
export function useRowScroll(viewport: RefObject<HTMLDivElement | null>, focused: unknown, enabled: boolean, items: string, page: unknown, restored?: RefObject<boolean>) {
  const lastPage = useRef(page);
  const lastRow = useRef<Element | null>(null);
  useEffect(() => {
    if (!enabled || document.documentElement.hasAttribute("data-pointer-navigation")) return;
    const box = viewport.current;
    const element = box?.querySelector<HTMLElement>(".is-focused");
    if (!box || !element) return;
    const arrived = lastPage.current !== page;
    lastPage.current = page;
    const row = element.closest(RAIL) ? element.closest(ROW) ?? element : element;
    const sameRow = row === lastRow.current && row !== element;
    lastRow.current = row;
    if (restored?.current) { restored.current = false; return; }
    if (sameRow) return;
    const behavior = navigationScrollBehavior(arrived || matchMedia("(prefers-reduced-motion: reduce)").matches);
    const go = (top: number) => {
      const target = Math.max(0, Math.min(box.scrollHeight - box.clientHeight, top));
      // In a grid or a list one press follows another before the page has stopped: the movement under way
      // is steered to the new place instead of starting again from a standstill at every press.
      if (row === element) return scrollGridTo(box, target, behavior);
      if (Math.abs(box.scrollTop - target) > 1) box.scrollTo({ top: target, behavior });
    };
    if (element.closest("[data-top-action-scroll]")) return go(0);
    const list = Array.from(box.querySelectorAll<HTMLElement>(items));
    const rows = Array.from(box.querySelectorAll<HTMLElement>(ROW)).filter((section) => list.some((item) => section.contains(item)));
    // Something above every row, such as the player, is part of the top of the page.
    if (rows[0] && !element.closest(ROW) && element.compareDocumentPosition(rows[0]) & Node.DOCUMENT_POSITION_FOLLOWING) return go(0);
    const frame = box.getBoundingClientRect();
    const rect = row.getBoundingClientRect();
    const inset = parseFloat(getComputedStyle(box).scrollPaddingTop) || 0;
    // The first row brings the page to its top, unless something above it (the player) would
    // then leave part of the row under the bottom edge: it is then shown whole like any other.
    if (list[0] && row.contains(list[0]) && box.scrollTop + rect.bottom - frame.top <= box.clientHeight) return go(0);
    // The last row brings the page to its bottom, but never past its own title: a row taller
    // than the room under the hero would otherwise push its title under the faded top edge.
    const titled = row !== element ? box.scrollTop + rect.top - frame.top - inset : Infinity;
    if (list.at(-1) && row.contains(list.at(-1)!)) return go(Math.min(box.scrollHeight, titled));
    if (row !== element) return go(titled);
    // A single row of a list: keep it clear of the edges.
    // Measured as laid out (the selected one is still growing) and from where the page is going to stop.
    const pad = frame.height * .18;
    const height = element.offsetHeight || rect.height;
    const top = box.scrollTop + rect.top + (rect.height - height) / 2 - frame.top;
    const shown = top - scrollGridTarget(box);
    if (shown < pad) go(top - pad);
    else if (shown + height > frame.height - pad) go(top + height - frame.height + pad);
  }, [viewport, focused, enabled, items, page, restored]);
}
