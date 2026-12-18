import { motion } from "motion/react";
import { BOX, useDirect, useLoop, type SceneProps } from "./director";

/**
 * Discord: chat bubbles pop up around Aster, one on each side, each typing its three dots;
 * the eye turns to whoever speaks, then smiles, and the room goes quiet before the next round.
 */
const BUBBLES = [
  { x: -62, y: -30, w: 46, flip: false, look: { x: -.9, y: -.7 } },
  { x: 116, y: -42, w: 40, flip: true, look: { x: .9, y: -.8 } },
  { x: -54, y: -74, w: 34, flip: false, look: { x: -.6, y: -1 } },
] as const;
const PHASES = [1300, 1300, 1200, 1100, 800] as const;

export function ChatScene({ reduced }: SceneProps) {
  const phase = useLoop(PHASES, reduced, 2);
  const shown = phase === 4 ? 0 : Math.min(phase + 1, BUBBLES.length);
  useDirect(phase === 3 ? { mood: "happy" } : phase === 4 ? { mood: "idle" } : { mood: "look", look: BUBBLES[phase].look });
  return <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
    {BUBBLES.map(({ x, y, w, flip }, i) => <motion.g key={i} initial={false}
      style={{ originX: flip ? 0 : 1, originY: 1 }}
      animate={{ opacity: i < shown ? 1 : 0, scale: i < shown ? 1 : .5 }}
      transition={reduced ? { duration: 0 } : i < shown ? { type: "spring", stiffness: 420, damping: 20 } : { duration: .3 }}>
      <g transform={`translate(${x} ${y})`}>
        <path className="scene-paper" d={flip
          ? `M0 0H${w}Q${w + 6} 0 ${w + 6} 6V18Q${w + 6} 24 ${w} 24H8L0 31V6Q0 0 6 0Z`
          : `M6 0H${w}Q${w + 6} 0 ${w + 6} 6V31L${w - 2} 24H6Q0 24 0 18V6Q0 0 6 0Z`} />
        {[0, 1, 2].map((d) => <circle key={d} className={`scene-ink${reduced || i !== phase ? "" : " scene-typing"}`}
          cx={(w + 6) / 2 - 8 + d * 8} cy="12" r="2.6" style={{ animationDelay: `${d * .15}s` }} />)}
      </g>
    </motion.g>)}
  </svg>;
}
