import { motion } from "motion/react";
import { BOX, useDirect, useLoop, type SceneProps } from "./director";

/**
 * Films and series (Stremio): a small screen beside Aster. The play mark pulses, then the picture
 * starts (bands of light drift across it) and Aster watches, surprised once, then pleased.
 */
const PHASES = [1300, 2200, 600, 1500] as const;

export function ScreenScene({ reduced, side = "left" }: SceneProps & { side?: "left" | "right" }) {
  const phase = useLoop(PHASES, reduced, 1);
  const sign = side === "left" ? -1 : 1;
  useDirect(phase === 2 ? { mood: "surprised" } : phase === 3 ? { mood: "happy" } : { mood: "look", look: { x: sign, y: .2 } });
  const left = side === "left" ? -88 : 116;
  const playing = phase !== 0;
  return <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
    <defs><clipPath id="scene-screen-clip"><rect x={left + 4} y="38" width="68" height="40" rx="4" /></clipPath></defs>
    <rect className="scene-paper" x={left} y="34" width="76" height="48" rx="7" />
    <path className="scene-stroke is-thin" d={`M${left + 30} 92H${left + 46}M${left + 38} 82V92`} />
    <g clipPath="url(#scene-screen-clip)">
      {[0, 1, 2].map((i) => <rect key={i} className={`scene-ghost-fill${playing && !reduced ? " scene-pan" : ""}`}
        x={left + 4} y={42 + i * 12} width="30" height="7" rx="3.5" style={{ animationDelay: `${-i * .9}s` }} />)}
    </g>
    <motion.path className="scene-ink" d={`M${left + 32} 49L${left + 47} 58L${left + 32} 67Z`}
      style={{ originX: .4, originY: .5 }} initial={false}
      animate={{ opacity: playing ? 0 : 1, scale: playing || reduced ? 1 : [1, 1.18, 1] }}
      transition={{ duration: reduced ? 0 : playing ? .25 : .65, repeat: playing || reduced ? 0 : 1 }} />
  </svg>;
}
