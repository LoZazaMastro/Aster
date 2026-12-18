import { motion } from "motion/react";
import { useEffect, useId, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { COUNTER, COUNTER_PATH, MONOGRAM_BOX, MONOGRAM_PATH, PUPIL, WORDMARK_BOX, WORDMARK_EYE_OFFSET, WORDMARK_PATH } from "../brandMark";
import { eyeSound } from "../sound";
import "./aster-eye.css";

/**
 * The «a» of the Aster mark, alive: the dot is a pupil inside the counter, the counter has lids.
 * Only the eye moves; the letters stay still.
 */
export type EyeMood = "idle" | "look" | "happy" | "thinking" | "surprised" | "sleepy" | "loading" | "yes" | "no" | "closed" | "hidden" | "squint" | "smile";
export type EyeLook = { x: number; y: number };

type Pose = { x: number; y: number; scale: number; top: number; bottom: number };

// How far the pupil can travel from the centre before touching the counter (an ellipse is enough inside the squircle).
const REACH = { x: 17.5, y: 20 };
const SOCKET = COUNTER.bottom - COUNTER.top;
const CENTER = { x: (COUNTER.left + COUNTER.right) / 2, y: (COUNTER.top + COUNTER.bottom) / 2 };
const open: Pose = { x: 0, y: 0, scale: 1, top: 0, bottom: 0 };

function within(x: number, y: number) {
  const k = Math.hypot(x / REACH.x, y / REACH.y);
  return k > 1 ? { x: x / k, y: y / k } : { x, y };
}

export const HAPPY_OFFSET_Y = -6;
export const PUPIL_SPRING = { type: "spring", stiffness: 260, damping: 24 } as const;

function pose(mood: EyeMood, look?: EyeLook): Pose {
  switch (mood) {
    case "look": return { ...open, ...within((look?.x ?? 0) * REACH.x, (look?.y ?? 0) * REACH.y) };
    case "happy": return { x: 0, y: HAPPY_OFFSET_Y, scale: 1, top: 0, bottom: .5 };
    case "thinking": return { x: 12, y: -7, scale: .92, top: .16, bottom: 0 };
    case "surprised": return { x: 0, y: 0, scale: .72, top: 0, bottom: 0 };
    case "sleepy": return { x: 0, y: 6, scale: 1, top: .56, bottom: .06 };
    // The lids overlap a hair, so no light line shows where they meet.
    case "closed": return { x: 0, y: 0, scale: 1, top: .51, bottom: .51 };
    // A smile, the eye of someone grinning: the cheek pushes a deeply arched lower lid up, the open part
    // of the eye narrows to an upturned crescent (like ^), and the pupil rides up and in, peeking above it.
    case "smile": return { x: 0, y: -21, scale: .74, top: 0, bottom: .44 };
    case "squint": return { x: 0, y: 0, scale: .9, top: .3, bottom: .26 };
    case "hidden": return { x: 0, y: 0, scale: 0, top: 0, bottom: 0 };
    default: return open;
  }
}

/**
 * Where to look to see `target` from the eye drawn in `eye` (both on screen): the direction, at full
 * reach unless the target is close. The setup guide follows the focus with it; the Home intro, each new piece.
 */
export function gazeAt(eye: DOMRect, target: DOMRect): EyeLook {
  const dx = target.left + target.width / 2 - (eye.left + eye.width / 2);
  const dy = target.top + target.height / 2 - (eye.top + eye.height / 2);
  const d = Math.hypot(dx, dy) || 1;
  const m = Math.min(1, d / (eye.height * 1.6));
  return { x: Number((dx / d * m).toFixed(2)), y: Number((dy / d * m).toFixed(2)) };
}

const random = (min: number, max: number) => min + Math.random() * (max - min);
const motionPreference = "(prefers-reduced-motion: reduce)";
const readMotionPreference = () => matchMedia(motionPreference).matches;

function subscribeMotionPreference(notify: () => void) {
  const media = matchMedia(motionPreference);
  media.addEventListener("change", notify);
  return () => media.removeEventListener("change", notify);
}

export function useMascotReducedMotion() {
  return useSyncExternalStore(subscribeMotionPreference, readMotionPreference, () => false);
}

export function AsterEye({ mood = "idle", look, wordmark = false, size, label, className = "", dot, blinking = true, sounds = false, softLids = false }: {
  mood?: EyeMood;
  /** Direction for the "look" mood, each axis from -1 to 1. */
  look?: EyeLook;
  /** Draw the whole word, with the eye in its «a». */
  wordmark?: boolean;
  /** CSS height of the mark. */
  size?: string;
  label?: string;
  className?: string;
  /** Pupil colour; defaults to the Aster accent. */
  dot?: string;
  blinking?: boolean;
  /** Blinks make their tiny sound (only for the opening pieces and the guide). */
  sounds?: boolean;
  /** The lids morph slowly both ways (a smile that comes and goes, never a cut). */
  softLids?: boolean;
}) {
  const reduced = useMascotReducedMotion();
  const clip = useId().replace(/:/g, "");
  const [wander, setWander] = useState({ x: 0, y: 0 });
  const [blink, setBlink] = useState(false);
  const [beat, setBeat] = useState(0);
  const alive = useRef(true);
  useEffect(() => () => { alive.current = false; }, []);

  // Idle: short saccades with pauses, sometimes back to the centre, like an eye taking in a room.
  useEffect(() => {
    if (reduced || (mood !== "idle" && mood !== "loading")) { setWander({ x: 0, y: 0 }); return; }
    let timer = 0;
    // Waiting: the eye looks up and around like someone killing time, with long pauses.
    const waiting = mood === "loading";
    const spots = [{ x: -.7, y: -.6 }, { x: .7, y: -.55 }, { x: 0, y: -.75 }, { x: .85, y: .1 }, { x: -.85, y: .05 }, { x: 0, y: 0 }];
    let last = -1;
    const step = () => {
      if (waiting) {
        let next = Math.floor(Math.random() * spots.length);
        if (next === last) next = (next + 1) % spots.length;
        last = next;
        setWander(within(spots[next].x * REACH.x, spots[next].y * REACH.y));
      } else {
        const centre = Math.random() < .3;
        setWander(centre ? { x: 0, y: 0 } : within(random(-1, 1) * REACH.x, random(-.8, .8) * REACH.y));
      }
      timer = window.setTimeout(step, waiting ? random(1100, 2600) : random(700, 2400));
    };
    timer = window.setTimeout(step, 500);
    return () => window.clearTimeout(timer);
  }, [mood, reduced]);

  // Blinks every few seconds, now and then twice; slower when sleepy.
  useEffect(() => {
    if (reduced || !blinking || mood === "closed" || mood === "hidden") return;
    let timer = 0;
    const close = (twice: boolean) => {
      setBlink(true);
      if (sounds) eyeSound.blink();
      timer = window.setTimeout(() => {
        setBlink(false);
        timer = twice ? window.setTimeout(() => close(false), 170) : window.setTimeout(next, random(...(mood === "sleepy" ? [1600, 3200] : [2400, 6200]) as [number, number]));
      }, mood === "sleepy" ? 260 : 120);
    };
    const next = () => close(Math.random() < .18);
    timer = window.setTimeout(next, random(900, 2600));
    // A mood that changes mid-blink must not leave the lids shut.
    return () => { window.clearTimeout(timer); setBlink(false); };
  }, [blinking, mood, reduced, sounds]);

  // Nod and shake are short gestures that repeat while the mood lasts.
  useEffect(() => {
    if (reduced || (mood !== "yes" && mood !== "no")) return;
    const id = window.setInterval(() => setBeat((value) => value + 1), 1300);
    return () => window.clearInterval(id);
  }, [mood, reduced]);

  const idlePosition = reduced ? open : wander;
  const target = mood === "idle" ? { ...open, ...idlePosition }
    : mood === "loading" ? { ...open, ...idlePosition, scale: .9, top: .08 } : pose(mood, look);
  const pupilTransition: object = mood === "hidden" ? { duration: .12 } : mood === "loading" ? { type: "spring", stiffness: 120, damping: 20 } : mood === "idle" ? { type: "spring", stiffness: 420, damping: 32, mass: .6 }
    : PUPIL_SPRING;
  const gesture = mood === "yes" ? { y: [0, 7, -3, 0] } : mood === "no" ? { x: [0, -12, 12, -8, 0] } : undefined;
  const lidTop = blink ? .54 : target.top;
  const lidBottom = blink ? .5 : target.bottom;
  // A smile grows and fades slowly (softLids): the lids morph, never snap.
  const lidTiming = blink ? { duration: .07, ease: "easeIn" as const } : softLids
    ? { duration: .48, ease: [.45, 0, .2, 1] as const }
    : { duration: .16, ease: "easeOut" as const };
  const arch = blink ? 0 : mood === "smile" ? 1 : mood === "happy" ? .55 : 0;

  const eye = <>
    <clipPath id={clip}><path d={COUNTER_PATH} /></clipPath>
    {/* Lids reach a little into the letter (same ink), so no hairline shows where they meet it. */}
    <clipPath id={`${clip}-lid`}><path d={COUNTER_PATH} transform={`translate(${CENTER.x} ${CENTER.y}) scale(1.05) translate(${-CENTER.x} ${-CENTER.y})`} /></clipPath>
    <g clipPath={`url(#${clip})`}>
      <motion.g key={mood === "yes" || mood === "no" ? `${mood}-${beat}` : "still"} animate={reduced ? undefined : gesture}
        transition={{ duration: mood === "no" ? .55 : .42, ease: "easeInOut" }}>
        <motion.circle className="aster-eye-pupil" cx={PUPIL.cx} cy={PUPIL.cy} r={PUPIL.r} style={{ fill: dot }}
          initial={false} animate={{ x: target.x, y: target.y, scale: target.scale }} transition={reduced ? { duration: 0 } : pupilTransition} />
      </motion.g>
    </g>
    <g clipPath={`url(#${clip}-lid)`}>
      {/* Lids: the same ink as the letter, closing from above and rising from below. */}
      <motion.rect className="aster-eye-lid" x={COUNTER.left - 4} y={COUNTER.top - 4} width={COUNTER.right - COUNTER.left + 8}
        initial={false} animate={{ height: 4 + lidTop * SOCKET }} transition={reduced ? { duration: 0 } : lidTiming} />
      <motion.path className="aster-eye-lid" initial={false}
        animate={{ d: lowerLid(lidBottom, arch) }} transition={reduced ? { duration: 0 } : lidTiming} />
    </g>
  </>;

  const box = wordmark ? WORDMARK_BOX : MONOGRAM_BOX;
  const style = { "--aster-eye-size": size } as CSSProperties;
  return <svg className={`aster-eye${wordmark ? " is-wordmark" : ""} ${className}`.trim()} viewBox={`0 0 ${box.width} ${box.height}`}
    style={style} role={label ? "img" : undefined} aria-label={label} aria-hidden={label ? undefined : true} data-mood={mood}>
    <path className="aster-eye-letters" d={wordmark ? WORDMARK_PATH : MONOGRAM_PATH} />
    {wordmark ? <g transform={`translate(0 ${WORDMARK_EYE_OFFSET})`}>{eye}</g> : eye}
  </svg>;
}

/**
 * Lower lid: a band rising from the bottom of the counter; when smiling its top edge arches upward
 * (`curve`: 0 flat, .55 happy, 1 the full smile). Always one cubic, so every lid morphs into every other.
 */
function lowerLid(amount: number, curve: number) {
  const bottom = COUNTER.bottom + 4;
  const edge = bottom - 4 - amount * SOCKET;
  const left = COUNTER.left - 4;
  const right = COUNTER.right + 4;
  const mid = (left + right) / 2;
  const happy = Math.min(1, curve / .55);
  const smile = Math.max(0, Math.min(1, (curve - .55) / .45));
  // Happy: a plain arch (the quadratic it always was, written as a cubic), centred on `edge`.
  const arch = Math.min(14, amount * SOCKET * .55) * happy;
  // The smile: a rounder dome, parallel to the top of the counter, whose crown rises a further `arch`:
  // what is left of the eye is an upturned crescent, like ^.
  const sides = edge + arch;
  const crown = edge - arch * (1 + smile * .15);
  const reach = (mid - left) * (2 / 3 - smile * .55);
  // The quadratic's control point, raised to a cubic; for the smile, the controls that put the crown at `crown`.
  const control = (sides - arch * 4 / 3) * (1 - smile) + ((crown - .25 * sides) / .75) * smile;
  return `M${left} ${bottom}L${left} ${sides}C${left + reach} ${control} ${right - reach} ${control} ${right} ${sides}L${right} ${bottom}Z`;
}
