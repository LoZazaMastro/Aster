import { motion, useReducedMotion } from "motion/react";
import { useEffect, useState, type CSSProperties } from "react";
import { MONOGRAM_PATH, WORDMARK_BOX, WORDMARK_PATH } from "../brandMark";
import { eyeSound } from "../sound";
import { AsterEye, type EyeLook, type EyeMood } from "./AsterEye";
import "./aster-intro.css";

/**
 * Opening of Aster. The startup animation uses the illuminated drawing of the monogram.
 * Only the «a» comes alive; the other letters only enter.
 *  - awaken:  the word is there, the eye is shut; it opens, looks around, blinks and settles.
 *  - stroke:  the «a» is drawn by a line of light, the pupil pops in, the letters follow its gaze.
 *  - glance:  the eye alone looks around the dark, notices you, smiles; the word unrolls beside it.
 */
export type IntroVariant = "awaken" | "stroke" | "glance";
export const STARTUP_INTRO_VARIANT: IntroVariant = "stroke";
/** Time before the intro reaches its resting pose; the app can leave from here on. */
export const INTRO_DURATION = 2600;

type Beat = [at: number, mood: EyeMood, look?: EyeLook];
const SCRIPTS: Record<IntroVariant, Beat[]> = {
  awaken: [[0, "closed"], [900, "surprised"], [1150, "look", { x: -.9, y: -.1 }], [1550, "look", { x: .9, y: .15 }],
    [1950, "look", { x: 0, y: 0 }], [2250, "happy"], [2700, "idle"]],
  stroke: [[0, "hidden"], [950, "surprised"], [1200, "look", { x: 1, y: .1 }], [1900, "look", { x: 0, y: 0 }],
    [2300, "happy"], [2700, "idle"]],
  glance: [[0, "closed"], [250, "look", { x: -.8, y: -.6 }], [650, "look", { x: .85, y: -.3 }], [1050, "look", { x: .3, y: .7 }],
    [1400, "surprised"], [1750, "happy"], [2150, "look", { x: 1, y: 0 }], [2700, "idle"]],
};

// Sound follows the picture: one small cue per gesture, the signature chime on the smile.
type Cue = keyof typeof eyeSound;
const SOUNDS: Record<IntroVariant, [at: number, cue: Cue][]> = {
  awaken: [[120, "letters"], [900, "open"], [1150, "glance"], [1550, "glance"], [1950, "glance"], [2250, "happy"]],
  stroke: [[0, "draw"], [950, "pop"], [1250, "letters"], [1900, "glance"], [2300, "happy"]],
  glance: [[220, "open"], [650, "glance"], [1050, "glance"], [1400, "surprised"], [1750, "happy"], [1950, "letters"]],
};

export function AsterIntro({ variant, label, silent = false, diving = false }: {
  variant: IntroVariant;
  label?: string;
  silent?: boolean;
  diving?: boolean;
}) {
  const reduced = useReducedMotion();
  const [beat, setBeat] = useState(0);
  const [done, setDone] = useState(!!reduced);
  const script = SCRIPTS[variant];
  useEffect(() => {
    if (reduced) return;
    const timers = script.map(([at], index) => window.setTimeout(() => setBeat(index), at));
    timers.push(window.setTimeout(() => setDone(true), INTRO_DURATION));
    if (!silent) for (const [at, cue] of SOUNDS[variant]) timers.push(window.setTimeout(() => eyeSound[cue](), at));
    return () => timers.forEach((timer) => window.clearTimeout(timer));
  }, [script, reduced, silent, variant]);
  const [, scripted, look] = reduced ? [0, "idle" as EyeMood] as Beat : script[beat];
  // After the piece the eye simply lives on (looks around, blinks) until the app is ready.
  const mood: EyeMood = diving ? "look" : scripted;

  // Letters "ster" sit in their own box so they can move while the «a» stays put.
  const ease = [0.22, 0.61, 0.36, 1] as const;
  const letters = reduced ? undefined : variant === "awaken" ? { initial: { opacity: 0, y: "18%" }, delay: .1 }
    : variant === "stroke" ? { initial: { opacity: 0, x: "-14%" }, delay: 1.25 }
    : { initial: { clipPath: "inset(0 100% 0 0)", opacity: 1 }, delay: 1.95 };
  const markEntry = reduced ? undefined : variant === "awaken" ? { initial: { opacity: 0, y: "10%" }, delay: 0 }
    : variant === "glance" ? { initial: { opacity: 0, scale: .82, x: "164%" }, delay: 0 } : undefined;
  const style = { "--intro-u": `calc(var(--intro-height) / ${WORDMARK_BOX.height})` } as CSSProperties;

  return <div className={`aster-intro is-${variant}`} style={style} role="img" aria-label={label ?? "Aster"} data-done={done || undefined}>
    <motion.div className="aster-intro-a" initial={markEntry?.initial ?? false} animate={{ opacity: 1, y: "0%", x: "0%", scale: 1 }}
      transition={variant === "glance" ? { opacity: { duration: .5 }, scale: { duration: .5, ease }, x: { delay: 1.85, duration: .7, ease } }
        : { duration: .7, ease, delay: markEntry?.delay }}>
      {variant === "stroke" && !reduced && <svg className="aster-intro-stroke" viewBox="0 0 104 107.6" aria-hidden="true">
        <motion.path d={MONOGRAM_PATH} pathLength={1} initial={{ pathLength: 0, opacity: 1 }}
          animate={{ pathLength: 1, opacity: [1, 1, 0] }} transition={{ pathLength: { duration: .9, ease: "easeInOut" }, opacity: { duration: 1.3, times: [0, .75, 1] } }} />
      </svg>}
      <motion.div className="aster-intro-a-fill" initial={variant === "stroke" && !reduced ? { opacity: 0 } : false}
        animate={{ opacity: 1 }} transition={{ delay: .75, duration: .35 }}>
        <AsterEye mood={mood} look={diving ? undefined : look} blinking={!diving && (done || variant !== "stroke")} sounds={!silent} />
      </motion.div>
    </motion.div>
    <motion.svg className="aster-intro-ster" viewBox={`104 0 ${WORDMARK_BOX.width - 104} ${WORDMARK_BOX.height}`} aria-hidden="true"
      initial={letters?.initial ?? false} animate={{ opacity: 1, x: "0%", y: "0%", clipPath: "inset(0 0% 0 0)" }}
      transition={{ duration: variant === "glance" ? .6 : .7, ease, delay: letters?.delay }}>
      <path d={WORDMARK_PATH} />
    </motion.svg>
  </div>;
}
