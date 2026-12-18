import { motion } from "motion/react";
import { BOX, useDirect, useLoop, type EyePose, type SceneProps } from "./director";

/**
 * Libraries: a gamepad under Aster. Its buttons light up one after another, like a combo being
 * typed in; the eye jumps to each, then smiles when the combo is done.
 */
const BUTTONS = [
  { id: "y", cx: 77, cy: 124 }, { id: "b", cx: 85, cy: 132 }, { id: "a", cx: 77, cy: 140 }, { id: "x", cx: 69, cy: 132 },
] as const;
const DPAD = { cx: 28, cy: 132 };
// Up, up, right on the pad, then Y, B, A: a combo of six presses and a smile.
const COMBO = ["up", "up", "right", "y", "b", "a"] as const;
const PHASES = [...COMBO.map(() => 420), 1500, 700];

export function GamepadScene({ reduced }: SceneProps) {
  const phase = useLoop(PHASES, reduced, COMBO.length + 1);
  const press = phase < COMBO.length ? COMBO[phase] : null;
  const button = BUTTONS.find(({ id }) => id === press);
  const pose: EyePose = press === null ? (phase === COMBO.length ? { mood: "happy" } : { mood: "look", look: { x: 0, y: .8 } })
    : button ? { mood: "look", look: { x: .7, y: .95 } } : { mood: "look", look: { x: -.7, y: .95 } };
  useDirect(pose);
  const lit = (id: string) => press === id;
  const spring = reduced ? { duration: 0 } : { duration: .12 };
  return <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
    <motion.g initial={false} animate={{ y: press && !reduced ? 1.2 : 0 }} transition={{ duration: .08 }}>
      <path className="scene-paper" d="M10 126C10 116 18 110 30 110H74C86 110 94 116 94 126L101 158C103 169 94 175 86 168L75 157H29L18 168C10 175 1 169 3 158Z" />
      <path className="scene-stroke is-thin" d="M45 120H59" />
      {/* D-pad: a plus; the arm pressed lights up. */}
      <path className="scene-stroke" d={`M${DPAD.cx - 9} ${DPAD.cy}H${DPAD.cx + 9}M${DPAD.cx} ${DPAD.cy - 9}V${DPAD.cy + 9}`} />
      <motion.path className="scene-light-stroke" d={`M${DPAD.cx} ${DPAD.cy - 2}V${DPAD.cy - 9}`} initial={false}
        animate={{ opacity: lit("up") ? 1 : 0 }} transition={spring} />
      <motion.path className="scene-light-stroke" d={`M${DPAD.cx + 2} ${DPAD.cy}H${DPAD.cx + 9}`} initial={false}
        animate={{ opacity: lit("right") ? 1 : 0 }} transition={spring} />
      {BUTTONS.map(({ id, cx, cy }) => <g key={id}>
        <circle className="scene-ink" cx={cx} cy={cy} r="3.8" />
        <motion.circle className="scene-light" cx={cx} cy={cy} r="4.6" initial={false}
          animate={{ opacity: lit(id) ? 1 : 0, scale: lit(id) ? 1 : .6 }} transition={spring} />
      </g>)}
    </motion.g>
  </svg>;
}
