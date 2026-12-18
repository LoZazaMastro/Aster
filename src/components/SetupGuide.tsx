import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { Layer, useInput } from "../input";
import { AsterEye, gazeAt, type EyeLook } from "./AsterEye";
import { EyeDirector, type EyePose } from "./asterScenes";
import { eyeSound } from "../sound";
import "./setup-guide.css";

/**
 * Aster as the guide of setup. Each step lays out a slot for it where its icon used to be (the
 * slot carries the eye's size and the room its scene takes, as CSS custom properties); the guide
 * measures that slot and puts the eye there, the scene around it and the bubble beside it, tail
 * toward the eye. So title, scene and bubble read as one block of the page.
 *
 * Moving on: the bubble goes, the scene's objects fade, Aster glides to the next step's slot
 * (looking where it goes) and the new scene and bubble come in. Going back plays it in reverse.
 * No dimming and no spotlights here: that is the language of the in-app guides; setup's stage
 * stays flat.
 *
 * Slot properties: --guide-eye (eye height, a length), --ext-t/-r/-b/-l (room the scene takes
 * around the eye, in eye heights). The eye sits at the slot's top left plus that room.
 */
/** Where the bubble goes: above or below the eye, beside it, or in the step's own reserved row
 *  (`.setup-guide-say`, right under Aster in the column; the guide sizes that row to the bubble). */
export type GuideBubbleSide = "above" | "below" | "right" | "say";
export type GuideSlot = {
  /** The slot, looked up in the current step. */
  selector: string;
  bubble: GuideBubbleSide;
  /** The step draws Aster itself in the slot: the guide keeps its place and its bubble, and shows no eye. */
  ghost?: boolean;
};
type Place = {
  x: number; y: number; h: number;
  /** `start`: `x` is the bubble's left edge, which never moves; the bubble grows and shrinks to the right only. */
  bubble: { x: number; y: number; width?: number; side: GuideBubbleSide; tail: number; start?: boolean };
  slot: { x: number; y: number; width: number; height: number };
  /** Measured because the step scrolled: Aster moves with the page at once, not with its glide. */
  instant?: boolean;
};

export const GUIDE_EYE_REM = 8;

/** Where the eye stood when a new language remounted the whole interface: the next guide starts there and
 *  glides on, instead of the eye vanishing and fading in elsewhere. Kept for a moment only. Written by the
 *  leaving guide's layout cleanup, which React runs before the new guide's layout effects. */
let handoff: { place: Place; at: number } | null = null;
const HANDOFF_MS = 1500;
function takeHandoff() {
  const left = handoff;
  handoff = null;
  return left && performance.now() - left.at < HANDOFF_MS ? left.place : null;
}
const EYE_RATIO = 104 / 107.6;

export type GuideProps = {
  /** One key per screen: the guide moves when it changes. */
  sceneKey: string;
  slot: GuideSlot | null;
  /** The bubble: one or more short lines, revealed one after the other. */
  lines: string[];
  /** A page inside the screen (Startup mode → Gaming Mode): the bubble fades out and back in where the new page
   *  puts it, instead of changing size and jumping while it is seen (request 160). Defaults to sceneKey. */
  bubbleKey?: string;
  lang?: string;
  /** The scene for this key; `focus` is the direction from the eye to the focused element. */
  scene?: (context: { focus?: EyeLook }) => ReactNode;
  /** Back (true) or forward. */
  back: boolean;
  reduced: boolean;
  /** Pupil colour, when the scene's pose doesn't set one. */
  dot?: string;
  /** Overlays in screen space, given where the eye is (the accent carousel). */
  children?: (eye: { x: number; y: number; h: number; smiling: boolean } | null) => ReactNode;
  /** Fade everything. */
  leaving?: boolean;
  /** Confirm can finish the spoken line on screens whose controls wait for it. */
  skipTypingWithConfirm?: boolean;
  /** The last A: the bubble goes, the eye stays open and looks straight ahead (the camera dives into it). */
  hush?: boolean;
};

function useRem() {
  const [rem, setRem] = useState(() => parseFloat(getComputedStyle(document.documentElement).fontSize) || 16);
  useEffect(() => {
    const read = () => setRem(parseFloat(getComputedStyle(document.documentElement).fontSize) || 16);
    window.addEventListener("resize", read);
    return () => window.removeEventListener("resize", read);
  }, []);
  return rem;
}

const length = (value: string, rem: number) => {
  const n = parseFloat(value);
  if (!Number.isFinite(n)) return 0;
  return value.trim().endsWith("rem") ? n * rem : n;
};
const number = (style: CSSStyleDeclaration, name: string) => parseFloat(style.getPropertyValue(name)) || 0;

/** Finds the slot in the current step and works out where eye and bubble go. */
function useSlotPlace(key: string, slot: GuideSlot | null, root: React.RefObject<HTMLDivElement | null>, rem: number) {
  const [place, setPlace] = useState<{ key: string; place: Place } | null>(null);
  useLayoutEffect(() => {
    if (!slot) return;
    let frame = 0;
    let stop = false;
    const started = performance.now();
    let watched: Element | null = null;
    let watchedContent: Element | null = null;
    const observer = new ResizeObserver(() => measure());
    const measure = (instant = false) => {
      const host = root.current?.closest(".setup");
      if (!host) return;
      const steps = host.querySelectorAll<HTMLElement>("main.setup-step");
      const target = steps[steps.length - 1]?.querySelector<HTMLElement>(slot.selector);
      if (!target) return;
      if (target !== watched) { if (watched) observer.unobserve(watched); observer.observe(target); watched = target; }
      // The step's content can grow (a list opening): the slot moves without changing size, so the content is watched too.
      const content = target.closest(".setup-step")?.firstElementChild ?? null;
      if (content && content !== watchedContent) { if (watchedContent) observer.unobserve(watchedContent); observer.observe(content); watchedContent = content; }
      const base = host.getBoundingClientRect();
      const r = target.getBoundingClientRect();
      if (!r.width || !r.height) return;
      const style = getComputedStyle(target);
      const h = length(style.getPropertyValue("--guide-eye"), rem) || r.height;
      const [t, right, , l] = ["--ext-t", "--ext-r", "--ext-b", "--ext-l"].map((name) => number(style, name));
      const x = r.left - base.left + l * h;
      const y = r.top - base.top + t * h;
      const w = h * EYE_RATIO;
      const gap = Math.max(14, 1.25 * rem);
      let bubble: Place["bubble"];
      const say = slot.bubble === "say" ? steps[steps.length - 1]?.querySelector<HTMLElement>(".setup-guide-say") : null;
      if (say) {
        const q = say.getBoundingClientRect();
        bubble = { x: q.left - base.left + q.width / 2, y: q.top - base.top, side: "say", tail: 0 };
      } else if (slot.bubble === "right") {
        const bx = x + w + right * h + gap;
        const room = r.right - base.left - bx;
        bubble = { x: bx, y: y + h / 2, width: room > 8 * rem ? room : undefined, side: "right", tail: 0 };
      } else if (slot.bubble === "below") {
        bubble = { x: x + w / 2, y: r.bottom - base.top + gap, side: "below", tail: 0 };
      } else {
        // Above me the bubble is always centred: on me, or on the place the slot names (`--bubble-center`, a share of
        // the slot's width, for a drawing wider than I am). The tail still leaves from my middle, wherever that falls.
        const mine = x + w * .45;
        const share = parseFloat(style.getPropertyValue("--bubble-center"));
        const half = (root.current?.querySelector<HTMLElement>(".setup-guide-bubble.is-above")?.offsetWidth ?? 0) / 2;
        // The page's own side margin, so the bubble never hangs out of it.
        const page = target.closest<HTMLElement>(".setup-step");
        const edge = Math.max(16, 1.5 * rem, page ? parseFloat(getComputedStyle(page).paddingLeft) || 0 : 0);
        // Andrea, 17 Dec (languages): the bubble may only widen to the right, since on its left the screen ends; its
        // left edge stays on the page margin and the tail stays on my middle.
        if (style.getPropertyValue("--bubble-anchor").trim() === "start") {
          const left = Math.round(Math.min(edge, mine - 2 * rem));
          bubble = { x: left, y: r.top - base.top - gap, side: "above", tail: Math.round(mine - left), start: true };
          const next: Place = { x, y, h, bubble, slot: { x: r.left - base.left, y: r.top - base.top, width: r.width, height: r.height }, ...(instant ? { instant } : {}) };
          setPlace((old) => old && old.key === key && JSON.stringify(old.place) === JSON.stringify(next) ? old : { key, place: next });
          return;
        }
        const wanted = Number.isFinite(share) ? r.left - base.left + share * r.width : mine;
        // Never over the screen's edge: a long line near a side slides in, and the tail follows me.
        const centre = half && base.width > 2 * (half + edge) ? Math.min(base.width - edge - half, Math.max(edge + half, wanted)) : wanted;
        bubble = { x: Math.round(centre), y: r.top - base.top - gap, side: "above", tail: Math.round(mine - centre) };
      }
      const next: Place = { x, y, h, bubble, slot: { x: r.left - base.left, y: r.top - base.top, width: r.width, height: r.height }, ...(instant ? { instant } : {}) };
      setPlace((old) => old && old.key === key && JSON.stringify(old.place) === JSON.stringify(next) ? old : { key, place: next });
    };
    const loop = () => {
      measure();
      if (!stop && performance.now() - started < 1600) frame = requestAnimationFrame(loop);
    };
    loop();
    const resized = () => measure();
    // A step that scrolls (a list opening under a field) carries Aster and its bubble along with it.
    const scrolled = () => measure(true);
    window.addEventListener("resize", resized);
    document.addEventListener("scroll", scrolled, { capture: true, passive: true });
    return () => { stop = true; cancelAnimationFrame(frame); observer.disconnect(); window.removeEventListener("resize", resized); document.removeEventListener("scroll", scrolled, { capture: true }); };
  }, [key, slot?.selector, slot?.bubble, rem]); // eslint-disable-line react-hooks/exhaustive-deps
  return place;
}

export function SetupGuide({ sceneKey, slot, lines, bubbleKey, lang, scene, back, reduced, dot, children, leaving = false, hush = false, skipTypingWithConfirm = true }: GuideProps) {
  const rem = useRem();
  // While Aster is still saying its line, A finishes it; then A goes back to the step.
  const typing = useRef(false);
  const [skip, setSkip] = useState(0);
  const onTyping = useCallback((value: boolean) => { typing.current = value; }, []);
  const finishLine = () => setSkip((value) => value + 1);
  useInput((action) => {
    if (action !== "a" || !typing.current) return false;
    finishLine();
    return "silent";
  }, Layer.setup + 4, !!slot && !leaving && skipTypingWithConfirm);
  const root = useRef<HTMLDivElement>(null);
  // Before the slot is measured (the eye's first frame), see whether a remounted guide left its place.
  const arrivedFrom = useRef<Place | null>(null);
  useLayoutEffect(() => { if (!arrivedFrom.current) arrivedFrom.current = takeHandoff(); }, []);
  const measured = useSlotPlace(sceneKey, slot, root, rem);
  // The last place stays while Aster fades out on a step without it, or until the next slot shows.
  const at = measured?.place ?? null;
  const here = !!slot && measured?.key === sceneKey;
  const shown = !!slot && !leaving && !!at;
  const eyeH = GUIDE_EYE_REM * rem;
  const eyeW = eyeH * EYE_RATIO;
  const scale = at ? at.h / eyeH : 1;
  const arrived = arrivedFrom.current;
  const leavingPlace = useRef<Place | null>(null);
  leavingPlace.current = shown && !hush && !slot?.ghost ? at : null;
  useLayoutEffect(() => () => {
    handoff = leavingPlace.current ? { place: leavingPlace.current, at: performance.now() } : null;
  }, []);

  // ---- The reserved row under Aster takes the bubble's height, so the title below never moves under it.
  const bubbleRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const bubble = bubbleRef.current;
    const host = root.current?.closest(".setup");
    if (!bubble || !host || at?.bubble.side !== "say") return;
    const steps = host.querySelectorAll<HTMLElement>("main.setup-step");
    const say = steps[steps.length - 1]?.querySelector<HTMLElement>(".setup-guide-say");
    if (!say) return;
    const fit = () => { say.style.height = bubble.offsetHeight + "px"; };
    const observer = new ResizeObserver(fit);
    observer.observe(bubble);
    fit();
    return () => observer.disconnect();
  });

  // ---- The eye: the scene directs it; while travelling it looks where it's going.
  const [pose, setPose] = useState<EyePose>({ mood: "idle" });
  const direct = useCallback((next: EyePose) => setPose(next), []);
  const [travel, setTravel] = useState<EyeLook | null>(null);
  const previous = useRef<Place | null>(null);
  if (!previous.current && arrived) previous.current = arrived;
  const travelTimer = useRef(0);
  useEffect(() => {
    const from = previous.current;
    previous.current = at;
    if (!from || !at || reduced) return;
    const dx = at.x - from.x;
    const dy = at.y - from.y;
    const d = Math.hypot(dx, dy);
    // Small re-measures while settling don't start a journey (and never cancel the one under way).
    if (d < 40) return;
    setTravel({ x: dx / d, y: dy / d * .8 });
    window.clearTimeout(travelTimer.current);
    travelTimer.current = window.setTimeout(() => setTravel(null), 620);
  }, [at?.x, at?.y]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => () => window.clearTimeout(travelTimer.current), []);
  const eyePose: EyePose = hush ? { mood: "look", look: { x: 0, y: 0 }, dot: pose.dot } : travel ? { mood: "look", look: travel } : pose;

  // ---- Where the focused element is, seen from the eye.
  const box = useRef<HTMLDivElement>(null);
  const [focus, setFocus] = useState<EyeLook>();
  useEffect(() => {
    const host = root.current?.closest(".setup");
    if (!host) return;
    let frame = 0;
    const read = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const steps = host.querySelectorAll<HTMLElement>("main.setup-step");
        const current = steps[steps.length - 1];
        const target = current?.querySelector<HTMLElement>(".is-focused") ?? null;
        const eye = box.current?.querySelector(".setup-guide-eye svg")?.getBoundingClientRect();
        if (!target || !eye) { setFocus(undefined); return; }
        const next = gazeAt(eye, target.getBoundingClientRect());
        setFocus((old) => old && old.x === next.x && old.y === next.y ? old : next);
      });
    };
    const observer = new MutationObserver(read);
    observer.observe(host, { subtree: true, attributes: true, attributeFilter: ["class"] });
    read();
    const settle = window.setTimeout(read, 900);
    return () => { observer.disconnect(); cancelAnimationFrame(frame); window.clearTimeout(settle); };
  }, [sceneKey]);

  const ease = [.16, 1, .3, 1] as const;
  const move = reduced || at?.instant ? { duration: 0 } : { duration: .62, ease };

  return <div className="setup-guide" ref={root} aria-hidden={!shown || undefined}>
    {at && <motion.div className="setup-guide-anchor" ref={box}
      style={{ width: eyeW * scale, height: eyeH * scale, "--guide-y": at.y / scale + "px", "--eye-h": eyeH + "px" } as CSSProperties}
      initial={arrived && !reduced ? { x: arrived.x, y: arrived.y, opacity: 1 }
        : reduced ? { x: at.x, y: at.y, opacity: 0 } : { x: at.x, y: at.y + 24, opacity: 0 }}
      animate={{ x: at.x, y: at.y, opacity: shown && !slot?.ghost ? 1 : 0 }}
      transition={{ x: move, y: move, opacity: { duration: reduced ? 0 : .3, delay: shown && !reduced ? .3 : 0 } }}>
      <motion.div className="setup-guide-eyebox" style={{ width: eyeW, height: eyeH, originX: 0, originY: 0 }}
        initial={{ scale: arrived && !reduced ? arrived.h / eyeH : scale }} animate={{ scale }} transition={move}>
        <EyeDirector.Provider value={direct}>
          <AnimatePresence initial custom={back}>
            {scene && here && <motion.div key={sceneKey} className="setup-guide-scene" custom={back}
              variants={{
                enter: (goingBack: boolean) => ({ opacity: 0, x: reduced ? 0 : goingBack ? -10 : 10 }),
                show: { opacity: 1, x: 0, transition: { duration: reduced ? 0 : .4, delay: reduced ? 0 : .5 } },
                leave: (goingBack: boolean) => ({ opacity: 0, x: reduced ? 0 : goingBack ? 10 : -10, transition: { duration: reduced ? 0 : .22 } }),
              }}
              initial="enter" animate="show" exit="leave">
              {scene({ focus })}
            </motion.div>}
          </AnimatePresence>
        </EyeDirector.Provider>
        <div className="setup-guide-eye" data-scene-body>
          <AsterEye mood={eyePose.mood} look={eyePose.look} dot={eyePose.dot ?? dot} sounds={false} blinking={!hush} />
        </div>
      </motion.div>
    </motion.div>}
    <AnimatePresence>
      {shown && !hush && here && at && lines.length > 0 && <motion.div key={bubbleKey ?? sceneKey} ref={bubbleRef}
        className={`setup-guide-bubble is-${at.bubble.side}${at.bubble.start ? " is-start" : ""}`}
        style={{ left: at.bubble.x, top: at.bubble.y, width: at.bubble.width, "--tail-x": at.bubble.tail + "px" } as CSSProperties}
        lang={lang}
        onClick={() => { if (typing.current) finishLine(); }}
        initial={reduced ? { opacity: 0 } : { opacity: 0, scale: .9 }} animate={{ opacity: 1, scale: 1 }}
        exit={{ opacity: 0, scale: reduced ? 1 : .95, transition: { duration: reduced ? 0 : .14 } }}
        transition={reduced ? { duration: .2 } : { type: "spring", stiffness: 420, damping: 30, delay: .62 }}>
        <BubbleText lines={lines} reduced={reduced} skip={skip} onTyping={onTyping} />
      </motion.div>}
    </AnimatePresence>
    {children?.(shown && here && at ? { x: at.x, y: at.y, h: at.h, smiling: eyePose.mood === "happy" } : null)}
  </div>;
}

/** Every line is typed out, the first of a screen and each new one on it alike (another colour,
 *  another language): the old line fades away and the new one types in, in a bubble that keeps its size. */
function BubbleText({ lines, reduced, skip, onTyping }: { lines: string[]; reduced: boolean; skip: number; onTyping?: (typing: boolean) => void }) {
  const key = lines.join("\n");
  const first = useRef(key);
  const opening = key === first.current;
  // Andrea, 14 Dec: where the bubble follows its text (the accent colours) it takes the width of the line that
  // is arriving, and moves to it. The width is given to the bubble as «--bubble-fit»; a bubble that keeps
  // its own width ignores it.
  const text = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const cell = text.current;
    const bubble = cell?.closest<HTMLElement>(".setup-guide-bubble");
    // A rapid reversal can reuse a leaving node. Presence keeps both copies
    // briefly and their DOM order does not identify the selected colour.
    const current = cell && Array.from(cell.children).find(child => child.getAttribute("data-guide-copy") === key);
    const lines = current?.querySelector<HTMLElement>(".setup-guide-lines");
    if (!bubble || !lines) return;
    const fit = () => {
      if (!lines.isConnected || !lines.offsetWidth) return;
      const style = getComputedStyle(bubble);
      const width = lines.offsetWidth + parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
      if (width > 0) bubble.style.setProperty("--bubble-fit", Math.ceil(width) + "px");
    };
    const observer = new ResizeObserver(fit);
    observer.observe(lines);
    fit();
    return () => observer.disconnect();
  }, [key]);
  return <div className="setup-guide-text" ref={text}>
    <AnimatePresence initial={false}>
      {/* Andrea, 17 Dec: a longer line used to fade out past the edge of a bubble already resized for the next.
          Now one thing at a time: the old line fades out inside its bubble (0.14 s), the bubble then takes the new
          width (setup-guide.css, 0.32 s after a 0.14 s wait), and only then does the new line come in and type. */}
      <motion.div key={key} data-guide-copy={key} initial={{ opacity: 0 }}
        animate={{ opacity: 1, transition: { duration: reduced ? .15 : .22, delay: reduced || opening ? 0 : .42 } }}
        exit={{ opacity: 0, transition: { duration: reduced ? .1 : .14 } }}>
        <Typed lines={lines} reduced={reduced} skip={skip} onTyping={onTyping} start={reduced ? 0 : opening ? 390 : 460} />
      </motion.div>
    </AnimatePresence>
  </div>;
}

/** The bubble's text, typed out a character at a time; the rest is there but transparent, so the bubble never resizes. */
function Typed({ lines, reduced, skip, onTyping, start }: { lines: string[]; reduced: boolean; skip: number; onTyping?: (typing: boolean) => void; start: number }) {
  const total = lines.reduce((sum, line) => sum + line.length, 0);
  const [count, setCount] = useState(reduced ? Number.MAX_SAFE_INTEGER : 0);
  const skipAt = useRef(skip);
  // A line that is fading away stops where it is: its voice never runs on under the next one.
  const present = useIsPresent();
  const typing = count < total && present;
  useEffect(() => { onTyping?.(typing); }, [typing, onTyping]);
  useEffect(() => () => onTyping?.(false), [onTyping]);
  useEffect(() => {
    if (skip !== skipAt.current) { skipAt.current = skip; setCount(Number.MAX_SAFE_INTEGER); }
  }, [skip]);
  useEffect(() => {
    if (reduced || count >= total || !present) return;
    // A pause where one line ends and the next begins.
    let edge = 0;
    const ends = lines.map((line) => (edge += line.length));
    // Like the dialogue of a Nintendo game: a voiced blip every other letter, a breath at commas,
    // a longer stop after a sentence.
    const all = lines.join("");
    const last = count > 0 ? all[count - 1] : "";
    // Double speed: every pause is half as long; the blip comes every fourth letter, so the voice keeps its pace.
    const delay = count === 0 ? start : ends.includes(count) ? 260
      : /[.!?…]/.test(last) ? 150 : /[,;:]/.test(last) ? 75 : 16;
    const timer = window.setTimeout(() => {
      const next = all[count];
      if (next && /\S/.test(next) && count % 4 === 0) eyeSound.blip();
      setCount((value) => value + 1);
    }, delay);
    return () => window.clearTimeout(timer);
  }, [count, total, reduced, start, present]); // eslint-disable-line react-hooks/exhaustive-deps
  let used = 0;
  return <div className={`setup-guide-lines${typing ? "" : " is-done"}`} role="status" aria-live="polite">
    {lines.map((line, i) => {
      const visible = Math.max(0, Math.min(line.length, count - used));
      used += line.length;
      return <p key={i} aria-label={line}>
        <span aria-hidden="true">{line.slice(0, visible)}</span>
        <span aria-hidden="true" className="setup-guide-rest">{line.slice(visible)}</span>
        {i === lines.length - 1 && <>{"\u2060"}<span className="setup-guide-more" aria-hidden="true" /></>}
      </p>;
    })}
  </div>;
}
