import { motion } from "motion/react";
import { useId } from "react";
import { WORDMARK_BOX, WORDMARK_EYE_OFFSET, WORDMARK_PATH } from "../../brandMark";
import type { EyeLook } from "../AsterEye";
import { useDirect, useLoop, type SceneProps } from "./director";

/**
 * The rest of the wordmark beside the eye: «s», «t», «e», «r» come in one after another and then
 * stay still. With the eye of the «a» in front of them Aster says its name.
 * Drawn in the wordmark's own units, placed so its «a» falls exactly on the host's eye.
 */
const LETTERS = [[106, 200], [200, 270], [270, 378], [378, 447]] as const;

export function Letters({ reduced, delay = 0 }: SceneProps & { delay?: number }) {
  const clip = "scene-letters-" + useId().replace(/:/g, "");
  const top = WORDMARK_EYE_OFFSET;
  // One unit of the monogram is 1/107.6 of the eye's height; the layer is sized in those units.
  return <svg className="scene-letters" viewBox={`106 0 ${WORDMARK_BOX.width - 106} ${WORDMARK_BOX.height}`}
    style={{ left: `${106 / 104 * 100}%`, top: `${-top / 107.6 * 100}%`, height: `${WORDMARK_BOX.height / 107.6 * 100}%` }} aria-hidden="true">
    <defs>{LETTERS.map(([from, to], i) => <clipPath key={i} id={`${clip}-${i}`}><rect x={from} y="0" width={to - from} height={WORDMARK_BOX.height} /></clipPath>)}</defs>
    {LETTERS.map((_, i) => <motion.g key={i} clipPath={`url(#${clip}-${i})`}
      initial={reduced ? false : { opacity: 0, x: -14 }} animate={{ opacity: 1, x: 0 }}
      exit={{ opacity: 0, transition: { duration: .2 } }}
      transition={{ delay: reduced ? 0 : delay + i * .09, duration: .5, ease: [.16, 1, .3, 1] }}>
      <path className="scene-ink" d={WORDMARK_PATH} />
    </motion.g>)}
  </svg>;
}

/** Language: Aster looks at the language under focus and smiles when one is chosen. */
export function GreetScene({ reduced, focus, chosen }: SceneProps & { focus?: EyeLook; chosen: boolean }) {
  useDirect(chosen ? { mood: "happy" } : focus ? { mood: "look", look: focus } : { mood: "idle" });
  return <Letters reduced={reduced} delay={.45} />;
}

/** The last step: the full name again, a wink, a smile, a nod, and little sparks around. */
const SPARKS = [{ x: -30, y: -6, d: 0 }, { x: 470, y: 10, d: .7 }, { x: 150, y: -34, d: 1.4 }, { x: 330, y: 136, d: 2.1 }];

export function FarewellScene({ reduced }: SceneProps) {
  const phase = useLoop([1300, 260, 1600, 1300, 2600], reduced, 2);
  useDirect([{ mood: "idle" }, { mood: "closed" }, { mood: "happy" }, { mood: "yes" }, { mood: "idle" }][phase] as never);
  return <>
    <Letters reduced={reduced} delay={.2} />
    {!reduced && <svg className="scene-letters is-sparks" viewBox={`106 0 ${WORDMARK_BOX.width - 106} ${WORDMARK_BOX.height}`}
      style={{ left: `${106 / 104 * 100}%`, top: `${-WORDMARK_EYE_OFFSET / 107.6 * 100}%`, height: `${WORDMARK_BOX.height / 107.6 * 100}%` }} aria-hidden="true">
      {SPARKS.map(({ x, y, d }, i) => <g key={i} transform={`translate(${x} ${y})`}>
        <path className="scene-light scene-spark" style={{ animationDelay: `${d}s` }} d="M0-9Q1-1 9 0Q1 1 0 9Q-1 1-9 0Q-1-1 0-9Z" />
      </g>)}
    </svg>}
  </>;
}
