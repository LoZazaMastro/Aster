import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { Transition } from "motion/react";

export const railSpring = { stiffness: 420, damping: 42, mass: 0.9 } as const;

/** Time-scale the shelf spring for sustained inputs while keeping its damping ratio. */
export function railSpringAt(intervalMs: number) {
  const pace = Math.min(3.2, Math.max(1, 140 / Math.max(42, intervalMs)));
  return { stiffness: railSpring.stiffness * pace * pace, damping: railSpring.damping * pace, mass: railSpring.mass };
}

/** Shared springs: one physical feel across the whole shell. */
export const spring = {
  /** Shelves and grids: quick, no overshoot. */
  rail: { type: "spring", ...railSpring } as Transition,
  /** Focus pop on a single element: a touch of bounce. */
  pop: { type: "spring", stiffness: 520, damping: 30 } as Transition,
  /** Big, slow surfaces: pages, cards flying in. */
  soft: { type: "spring", stiffness: 160, damping: 24 } as Transition,
};

export const screenEntryDuration = .36;
export const screenEntryScale = .985;
export const ease = [0.2, 0.8, 0.2, 1] as const;

/** A replacement effect shares the current frame with the one it interrupted. */
export function animateFromTimeline(element: Element, frames: Keyframe[], timing: KeyframeAnimationOptions) {
  const animation = element.animate(frames, timing);
  const timelineTime = element.ownerDocument.timeline.currentTime;
  if (typeof timelineTime === "number") animation.startTime = timelineTime;
  return animation;
}

/** Current root font size in px; the layout is authored in rem and scales with the screen. */
export function useRem() {
  const read = () => parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
  const [rem, setRem] = useState(read);
  useEffect(() => {
    const onResize = () => setRem(read());
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  return rem;
}

/** Follows `value`, but only after it has been stable for `ms` (skips frames while scrolling fast). */
export function useSettled<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const t = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  return settled;
}

/** Replay the shell entrance when a mounted panel changes page, preserving its focus and scroll node. */
export function useScreenEntry<T extends HTMLElement>(page: string | number | null, existingRef?: RefObject<T | null>) {
  const localRef = useRef<T>(null);
  const ref = existingRef ?? localRef;
  const previous = useRef(page);
  useLayoutEffect(() => {
    const changed = previous.current !== page;
    previous.current = page;
    const panel = ref.current;
    if (!changed || !panel) return;
    const window = panel.ownerDocument.defaultView;
    if (page === null || !window || panel.ownerDocument.documentElement.classList.contains("is-settings-navigating") ||
        window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      panel.removeAttribute("data-screen-entry");
      return;
    }
    // A second destination can take over the panel while it is already fading in.
    // Keep that animation running so the new content inherits the visible opacity and scale.
    const entering = panel.getAnimations().some((animation) =>
      (animation.pending || animation.playState === "running") && "animationName" in animation &&
      (animation.animationName === "aster-screen-enter" || animation.animationName === "cinema-page-enter"));
    if (entering) return;
    const priorAnimation = panel.style.animationName;
    panel.style.animationName = "none";
    window.getComputedStyle(panel).animationName;
    panel.setAttribute("data-screen-entry", "");
    panel.style.animationName = priorAnimation;
  }, [page, ref]);
  useLayoutEffect(() => {
    const panel = ref.current;
    return () => panel?.removeAttribute("data-screen-entry");
  }, [ref]);
  return ref;
}
