import { useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type UIEvent } from "react";
import { flushSync } from "react-dom";
import { navigationScrollBehavior } from "../input";
import { scrollGridTarget, scrollGridTo, stopGridScroll } from "../hooks";

const overscan = 2;

type Geometry = { columns: number; height: number; pitch: number; top: number; viewport: number };
const initial: Geometry = { columns: 7, height: 0, pitch: 0, top: 0, viewport: 0 };

/** `aspect`: a tile's width to height, 2 / 3 for portrait covers, 1 for square ones, a console's own
 * box shape in the emulation library. */
function readGeometry(grid: HTMLDivElement, viewport: HTMLDivElement, aspect: number): Geometry | null {
  const tracks = getComputedStyle(grid).gridTemplateColumns.split(" ");
  const width = Number.parseFloat(tracks[0]);
  if (!(width > 0) || !viewport.clientHeight) return null;
  const height = width / aspect;
  const gap = Number.parseFloat(getComputedStyle(grid).rowGap) || 0;
  const scrollStyle = getComputedStyle(viewport);
  const top = Number.parseFloat(scrollStyle.paddingTop) || 0;
  return { columns: tracks.length, height, pitch: height + gap, top, viewport: viewport.clientHeight };
}

export type JustifiedRow = { start: number; end: number; top: number; height: number; lefts: number[]; widths: number[] };

/**
 * Boxes of different consoles in one collection (Andrea, 9 Dec): every row is as wide as the library and
 * its boxes share one height, close to the height of the portrait covers. Each row takes the boxes that
 * bring that height nearest to the target; the last row keeps the target height and starts on the left.
 */
export function justifyRows(aspects: number[], width: number, gap: number, rowGap: number, target: number): JustifiedRow[] {
  const count = aspects.length;
  /**
   * How the boxes from `start` to `end` stand in one row. Every row keeps within 4 % of the common
   * height; what is left to reach the edge goes to the spaces between the boxes, from half to twice the
   * usual space; only past that does the height give. The last row, when it can't reach the edge, keeps
   * the common height and starts on the left.
   */
  const shape = (start: number, end: number) => {
    let sum = 0;
    for (let n = start; n < end; n++) sum += aspects[n];
    const spaces = end - start - 1;
    const fill = (width - gap * spaces) / sum;
    if (end === count && fill > target) return { height: target, space: gap, short: true, open: false };
    // A single box too narrow to reach the edge even a third taller leaves the row open.
    if (!spaces) return { height: Math.min(fill, target * 1.3), space: gap, short: false, open: fill > target * 1.3 };
    let height = Math.min(Math.max(fill, target * .96), target * 1.04);
    let space = (width - sum * height) / spaces;
    const bounded = Math.min(Math.max(space, gap * .5), gap * 2);
    if (bounded !== space) {
      space = bounded;
      height = (width - space * spaces) / sum;
    }
    return { height, space, short: false, open: false };
  };
  // The breaks are chosen over the whole collection, not row by row: of every way to cut it into rows,
  // the one whose rows, as they will stand, stray least from the common height and the usual space
  // (squared, so one row far off costs more than several a little off).
  const cost = new Array<number>(count + 1).fill(Infinity);
  const cut = new Array<number>(count + 1).fill(0);
  cost[0] = 0;
  for (let end = 1; end <= count; end++) {
    for (let start = end - 1; start >= 0; start--) {
      const row = shape(start, end);
      // Past a few boxes the row only gets shorter.
      if (row.height < target * .5 && end - start > 1) break;
      const off = row.short ? 0 : Math.log(row.height / target);
      const spread = row.short ? 0 : Math.log(row.space / gap) * .25;
      // A row that stops short of the edge before the last one is what Andrea asked to avoid.
      const total = cost[start] + off * off + spread * spread + (row.open ? 100 : 0);
      if (total < cost[end]) { cost[end] = total; cut[end] = start; }
    }
  }
  const breaks: number[] = [];
  for (let end = count; end > 0; end = cut[end]) breaks.unshift(cut[end]);
  breaks.push(count);
  const rows: JustifiedRow[] = [];
  let top = 0;
  for (let b = 0; b < breaks.length - 1; b++) {
    const start = breaks[b], end = breaks[b + 1];
    const { height, space } = shape(start, end);
    const lefts: number[] = [], widths: number[] = [];
    let left = 0;
    for (let n = start; n < end; n++) {
      lefts.push(left);
      widths.push(aspects[n] * height);
      left += aspects[n] * height + space;
    }
    rows.push({ start, end, top, height, lefts, widths });
    top += height + rowGap;
  }
  return rows;
}

type Justified = { width: number; gap: number; rowGap: number; target: number; top: number; viewport: number };

/** The justified rows of a collection of boxes of mixed shapes, windowed like the grid below. */
export function useJustifiedRows(aspects: number[] | null, index: number, filter: string, active: boolean, reduced: boolean) {
  const grid = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const [geometry, setGeometry] = useState<Justified | null>(null);
  // The rows mounted, [first, last): the grid renders again when they change, not at every scrolled frame.
  const [[first, last], setSpan] = useState<readonly [number, number]>([0, 0]);
  const enabled = !!aspects;

  useLayoutEffect(() => {
    const element = grid.current;
    const box = scroller.current;
    if (!enabled || !element || !box || !active) return;
    const measure = () => {
      const width = element.clientWidth;
      if (!(width > 0) || !box.clientHeight) return;
      const style = getComputedStyle(element);
      const gap = Number.parseFloat(style.columnGap) || 0;
      const rowGap = Number.parseFloat(style.rowGap) || 0;
      // As tall as a portrait cover in the grid of the PC games: the columns that 13rem would give.
      const rem = Number.parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
      const columns = Math.max(1, Math.floor((width + gap) / (13 * rem + gap)));
      const target = (width - gap * (columns - 1)) / columns * 1.5;
      const top = Number.parseFloat(getComputedStyle(box).paddingTop) || 0;
      setGeometry((previous) => previous && previous.width === width && previous.gap === gap && previous.rowGap === rowGap &&
        previous.target === target && previous.top === top && previous.viewport === box.clientHeight
        ? previous : { width, gap, rowGap, target, top, viewport: box.clientHeight });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    observer.observe(box);
    return () => observer.disconnect();
  }, [enabled, active, filter]);

  const rows = useMemo(() => aspects && geometry
    ? justifyRows(aspects, geometry.width, geometry.gap, geometry.rowGap, geometry.target) : [], [aspects, geometry]);
  const rowOf = useMemo(() => {
    const owner: number[] = [];
    rows.forEach((row, r) => { for (let n = row.start; n < row.end; n++) owner[n] = r; });
    return owner;
  }, [rows]);

  useLayoutEffect(() => {
    if (!enabled) return;
    const box = scroller.current;
    box?.classList.remove("has-before");
    box?.scrollTo({ top: 0, behavior: "instant" });
  }, [enabled, filter]);

  const spanAt = (scrollTop: number): readonly [number, number] => {
    if (!geometry) return [0, 0];
    const reach = geometry.target * 2;
    let from = rows.findIndex((row) => geometry.top + row.top + row.height >= scrollTop - reach);
    if (from < 0) from = Math.max(0, rows.length - 1);
    let to = from;
    while (to < rows.length && geometry.top + rows[to].top <= scrollTop + geometry.viewport + reach) to += 1;
    return [from, to];
  };
  const showSpan = (next: readonly [number, number]) =>
    setSpan((current) => current[0] === next[0] && current[1] === next[1] ? current : next);
  // New rows (another collection, another size) are placed before the next paint.
  useLayoutEffect(() => { if (enabled) showSpan(spanAt(scroller.current?.scrollTop ?? 0)); }, [enabled, rows, geometry, filter]); // eslint-disable-line react-hooks/exhaustive-deps

  const onScroll = (event: UIEvent<HTMLDivElement>) => {
    const box = event.currentTarget;
    box.classList.toggle("has-before", box.scrollTop > 1);
    const next = spanAt(box.scrollTop);
    if (next[0] === first && next[1] === last) return;
    // A large wheel delta can leave every old card outside the viewport in one frame.
    const rowTop = (row: number) => (geometry?.top ?? 0) + (rows[row]?.top ?? 0);
    const uncovered = rowTop(first) > box.scrollTop || (last < rows.length && rowTop(last) < box.scrollTop + box.clientHeight);
    if (uncovered) flushSync(() => showSpan(next));
    else showSpan(next);
  };

  useLayoutEffect(() => {
    const box = scroller.current;
    const row = rows[rowOf[index]];
    if (!enabled || !active || document.documentElement.hasAttribute("data-pointer-navigation")) {
      if (box) stopGridScroll(box);
      return;
    }
    if (!box || !geometry || !row) return;
    const start = geometry.top + row.top;
    const end = start + row.height;
    const pad = geometry.viewport * .18;
    const at = scrollGridTarget(box);
    const target = start < at + pad ? start - pad : end > at + geometry.viewport - pad ? end - geometry.viewport + pad : at;
    if (target !== at) {
      const behavior = Math.abs(box.scrollTop - target) > geometry.viewport ? "instant" : navigationScrollBehavior(reduced);
      scrollGridTo(box, target, behavior);
    }
    showSpan(spanAt(box.scrollTop));
  }, [enabled, active, index, rows, rowOf, geometry, reduced]); // eslint-disable-line react-hooks/exhaustive-deps

  const windowTop = rows[first]?.top ?? 0;
  const lastRow = rows[rows.length - 1];
  return {
    grid, scroller, rows, rowOf, onScroll,
    start: rows[first]?.start ?? 0,
    end: rows[Math.max(first, last - 1)]?.end ?? 0,
    target: geometry?.target ?? 0,
    /** Where a box sits inside the painted window. */
    cell: (n: number): CSSProperties | undefined => {
      const row = rows[rowOf[n]];
      if (!row) return undefined;
      const k = n - row.start;
      return { insetInlineStart: row.lefts[k], insetBlockStart: row.top - windowTop, inlineSize: row.widths[k], blockSize: row.height };
    },
    range: lastRow ? { blockSize: `calc(${lastRow.top + lastRow.height}px + 12rem)` } as CSSProperties : undefined,
    position: lastRow ? {
      insetBlockStart: windowTop,
      blockSize: (rows[Math.max(first, last - 1)]?.top ?? 0) + (rows[Math.max(first, last - 1)]?.height ?? 0) - windowTop,
    } as CSSProperties : undefined,
  };
}

/** Keep a full scroll range while the painted grid only contains nearby rows. */
export function useLibraryRows(total: number, index: number, filter: string, aspect: number, active: boolean, reduced: boolean) {
  const grid = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const [geometry, setGeometry] = useState(initial);
  const [visibleRow, setVisibleRow] = useState(0);
  const { columns, height, pitch, top, viewport } = geometry;
  const rows = Math.ceil(total / columns);
  const screenRows = pitch ? Math.ceil(viewport / pitch) + 1 : 4;
  const first = Math.max(0, Math.min(rows - screenRows, visibleRow - overscan));
  const last = Math.min(rows, first + screenRows + overscan * 2);

  useLayoutEffect(() => {
    const element = grid.current;
    const box = scroller.current;
    if (!element || !box || !active) return;
    const measure = () => {
      const next = readGeometry(element, box, aspect);
      if (!next) return;
      setGeometry((previous) => previous.columns === next.columns && previous.height === next.height &&
        previous.pitch === next.pitch && previous.top === next.top &&
        previous.viewport === next.viewport ? previous : next);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    observer.observe(box);
    return () => observer.disconnect();
  }, [active, filter, aspect]);

  useLayoutEffect(() => {
    const box = scroller.current;
    box?.classList.remove("has-before");
    box?.scrollTo({ top: 0, behavior: "instant" });
    setVisibleRow(0);
  }, [filter]);

  const rowAt = (position: number) => Math.max(0, Math.floor((position - top) / pitch));
  const onScroll = (event: UIEvent<HTMLDivElement>) => {
    const box = event.currentTarget;
    box.classList.toggle("has-before", box.scrollTop > 1);
    if (!pitch) return;
    const row = rowAt(box.scrollTop);
    if (row === visibleRow) return;
    // A large wheel delta can leave every old card outside the viewport in one frame.
    if (row >= last - screenRows + 1 || row < first) flushSync(() => setVisibleRow(row));
    else setVisibleRow(row);
  };

  useLayoutEffect(() => {
    const box = scroller.current;
    if (!active || document.documentElement.hasAttribute("data-pointer-navigation")) {
      if (box) stopGridScroll(box);
      return;
    }
    if (!box || !pitch || index >= total) return;
    const start = top + Math.floor(index / columns) * pitch;
    const end = start + height;
    const pad = viewport * .18;
    const at = scrollGridTarget(box);
    const target = start < at + pad ? start - pad : end > at + viewport - pad ? end - viewport + pad : at;
    if (target !== at) {
      const behavior = Math.abs(box.scrollTop - target) > viewport ? "instant" : navigationScrollBehavior(reduced);
      scrollGridTo(box, target, behavior);
    }
    setVisibleRow(rowAt(box.scrollTop));
  }, [active, columns, height, index, pitch, reduced, top, total, viewport]);

  return {
    grid, scroller, columns, start: first * columns, end: last * columns, onScroll,
    /** A tile's height in CSS pixels; 0 until the grid has been measured. */
    tileHeight: height,
    // Written on the two boxes themselves, never as custom properties: those are inherited, and every row
    // scrolled past had Chromium work out the style of every tile, badge and icon again (measured, 21 Dec:
    // 7–17 ms each time, two frames lost at 120 Hz).
    range: pitch ? { blockSize: `calc(${rows ? (rows - 1) * pitch + height : 0}px + 12rem)` } as CSSProperties : undefined,
    position: pitch ? { insetBlockStart: first * pitch } as CSSProperties : undefined,
  };
}
