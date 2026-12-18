import { spring as generateSpring } from "motion/react";
import { useCallback, useLayoutEffect, useRef, type ReactNode } from "react";
import { useScrollFocus } from "../hooks";
import { padShelfRepeatMs } from "../input";
import { animateFromTimeline, railSpringAt } from "../motion";
import "./home-shelf.css";

const SAMPLE_MS = 1000 / 120;

type ShelfAnimation = {
  animation: Animation;
  card: HTMLElement;
  scroll: number;
  target: number;
  positions: number[];
};

function visualPosition(scrollLeft: number, motion: ShelfAnimation | null) {
  if (!motion) return { position: scrollLeft, velocity: 0 };
  const time = motion.animation.currentTime;
  const frame = typeof time === "number" ? Math.max(0, time / SAMPLE_MS) : 0;
  const index = Math.floor(frame);
  const a = motion.positions[index];
  const b = motion.positions[index + 1];
  if (a === undefined || b === undefined) return { position: scrollLeft - motion.scroll + motion.target, velocity: 0 };
  return {
    position: scrollLeft - motion.scroll + a + (b - a) * (frame - index),
    velocity: (b - a) * (1000 / SAMPLE_MS),
  };
}

function maxScroll(track: HTMLElement) {
  // A transform can extend the viewport's scrollable area. Measure the untransformed track.
  return Math.max(0, track.scrollWidth - track.clientWidth);
}

function useShelfTrack(enabled: boolean, focusKey: unknown) {
  const viewport = useRef<HTMLDivElement>(null);
  const track = useRef<HTMLDivElement>(null);
  const motion = useRef<ShelfAnimation | null>(null);
  const aligned = useRef(false);
  const previousRequestAt = useRef(-Infinity);

  const stop = useCallback((keepPosition = false) => {
    if (keepPosition) previousRequestAt.current = -Infinity;
    const current = motion.current;
    const box = viewport.current;
    if (!current) return;
    const position = box && keepPosition ? visualPosition(box.scrollLeft, current).position : undefined;
    motion.current = null;
    current.animation.cancel();
    if (box && track.current && position !== undefined) {
      box.scrollTo({ left: Math.max(0, Math.min(position, maxScroll(track.current))), behavior: "instant" });
    }
  }, []);

  const align = useCallback((card: HTMLElement, instant = false) => {
    const box = viewport.current;
    const strip = track.current;
    if (!box || !strip || card.parentElement !== strip) return;
    if (box.ownerDocument.documentElement.hasAttribute("data-pointer-navigation")) return;
    const previous = motion.current;
    // The focus event moves the row before React commits the same selection.
    if ((!instant && previous?.card === card) || !box.clientWidth) return;
    const window = box.ownerDocument.defaultView;
    if (!window) return;
    const first = strip.firstElementChild;
    const leading = first instanceof HTMLElement ? first.offsetLeft : 0;
    const limit = maxScroll(strip);
    const target = Math.max(0, Math.min(card.offsetLeft - leading, limit));
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (instant || !aligned.current || reduced) {
      aligned.current = true;
      previousRequestAt.current = -Infinity;
      stop();
      box.scrollTo({ left: target, behavior: "instant" });
      return;
    }
    const scroll = box.scrollLeft;
    const previousTarget = previous?.target ?? scroll;
    if (Math.abs(previousTarget - target) < 0.75 && (!previous || Math.abs(previous.scroll - scroll) < 0.75)) return;

    const { position, velocity } = visualPosition(scroll, previous);
    if (Math.abs(position - target) < 0.25 && Math.abs(velocity) < 4) {
      stop();
      box.scrollTo({ left: target, behavior: "instant" });
      return;
    }

    const now = window.performance.now();
    const interval = Math.min(now - previousRequestAt.current, padShelfRepeatMs() ?? Infinity);
    previousRequestAt.current = now;
    // Keep the viewport's scroll offset fixed while the compositor moves the track.
    // The sample at a retarget carries the visible position and speed into the next spring.
    // During a held direction, reduce the distance from the selection to the painted track.
    // Otherwise an abrupt reversal can still leave its new destination ahead of the track.
    const spring = railSpringAt(interval);
    const repetition = Math.max(0, Math.min(1, (185 - interval) / 85));
    const pace = 1 + repetition * (target < previousTarget ? .72 : .6);
    const curve = generateSpring({ ...spring, stiffness: spring.stiffness * pace * pace, damping: spring.damping * pace,
      keyframes: [position, target], velocity, restDelta: 0.1, restSpeed: 3 });
    const positions = [position];
    for (let frame = 1; frame <= 84; frame++) {
      const sample = curve.next(frame * SAMPLE_MS);
      positions.push(sample.done ? target : Math.max(0, Math.min(sample.value, limit)));
      if (sample.done) break;
    }
    positions[positions.length - 1] = target;
    const animation = animateFromTimeline(strip, positions.map((point) => ({ transform: `translateX(${scroll - point}px)` })), {
      duration: (positions.length - 1) * SAMPLE_MS,
      easing: "linear",
      fill: "forwards",
    });
    previous?.animation.cancel();
    const current = { animation, card, scroll, target, positions };
    motion.current = current;
    animation.onfinish = () => {
      if (motion.current !== current) return;
      stop();
      // Commit in the untransformed rail. At the end of a long translate, Chromium can clamp
      // scrollTo to the shorter painted overflow and jump back when the transform disappears.
      if (viewport.current === box && track.current === strip) {
        box.scrollTo({ left: Math.max(0, Math.min(target, maxScroll(strip))), behavior: "instant" });
      }
    };
  }, [stop]);

  useLayoutEffect(() => {
    if (!enabled) return;
    const strip = track.current;
    if (!strip) return;
    const active = strip.ownerDocument.activeElement;
    const card = active instanceof HTMLElement && active.parentElement === strip
      ? active : strip.querySelector<HTMLElement>(":scope > .is-focused");
    if (card) align(card);
  }, [align, enabled, focusKey]);

  useLayoutEffect(() => {
    const box = viewport.current;
    const strip = track.current;
    if (!enabled || !box || !strip) return;
    let width = box.clientWidth;
    const resize = new ResizeObserver(() => {
      if (box.clientWidth === width) return;
      width = box.clientWidth;
      const card = strip.querySelector<HTMLElement>(":scope > .is-focused");
      if (card) align(card, true);
    });
    resize.observe(box);
    return () => {
      resize.disconnect();
      stop();
      aligned.current = false;
    };
  }, [align, enabled, stop]);

  return { viewport, track, align, stop };
}

export function ShelfRail({ className = "", focusKey, align, homeLayout = false, onNearEnd, children }: {
  className?: string;
  homeLayout?: boolean;
  focusKey: unknown;
  align?: "nearest" | "start";
  onNearEnd?: () => void;
  children: ReactNode;
}) {
  const shelf = useShelfTrack(homeLayout, focusKey);
  useScrollFocus(shelf.viewport, focusKey, { axis: "x", align, enabled: !homeLayout });
  const pointer = homeLayout ? () => shelf.stop(true) : undefined;

  return <div className={`gp-rail ${className}`} data-home-shelf={homeLayout || undefined} ref={shelf.viewport}
    onPointerDownCapture={pointer} onWheelCapture={pointer}
    onFocusCapture={homeLayout ? (event) => {
      if (event.target instanceof HTMLElement) shelf.align(event.target);
    } : undefined}
    onScroll={onNearEnd ? (event) => {
      const box = event.currentTarget;
      const track = shelf.track.current;
      const limit = track ? maxScroll(track) : box.scrollWidth - box.clientWidth;
      if (limit - box.scrollLeft < box.clientWidth) onNearEnd();
    } : undefined}>
    {homeLayout ? <div ref={shelf.track} className="home-shelf-track">{children}</div> : children}
  </div>;
}
