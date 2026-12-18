import { useId } from "react";
import { motion } from "motion/react";
import { BOX } from "./director";

/* Wide wayfarers, one lens for one eye: a smoked lens across the counter, a heavy bar on top, the
   arms going back over the letter. A cut in the page colour keeps the glasses apart from the
   letter, so they read on ink (light theme) as on white (dark theme); the pupil glows through
   the smoke. Drawn in monogram units (viewBox 0 0 104 107.6). */
const LENS = "M15 38H89Q93 38 92.4 42.4L88.6 62Q86 76 71 76H33Q18 76 15.4 62L11.6 42.4Q11 38 15 38Z";
const ARMS = "M11 40L-6 33M93 40L110 33";
const BAR = "M10 39.5H94";

/**
 * Sunglasses for the «a». They drop in from above with a small tilt and settle with a bounce,
 * and lift off the same way. A scene layer of its own (viewBox of the monogram), placed after the scene's front layer.
 */
export function Sunglasses({ on, reduced, delay = .15 }: { on: boolean; reduced: boolean; delay?: number }) {
  const id = useId().replace(/:/g, "");
  // Andrea, 17 Dec: putting them on and off stuttered. They moved as an SVG group (redrawn by the main thread
  // every frame) while the whole setup was restyled for the theme's colour fade. Now they are their own layer
  // and move with one `transform` string, which the compositor runs on its own: 52 units up is 48.3 % of the
  // 107.6-unit box, the pivot (52, 56) is 50 % / 52 %.
  return <motion.svg className="scene-layer is-front scene-glasses" viewBox={BOX} aria-hidden="true" initial={false}
    style={{ transformOrigin: "50% 52%", willChange: "transform, opacity" }}
    animate={{ opacity: on ? 1 : 0, transform: on ? "translateY(0%) rotate(0deg)" : `translateY(-48.3%) rotate(${reduced ? 0 : -14}deg)` }}
    transition={reduced ? { duration: .2 } : on
      ? { type: "spring", stiffness: 300, damping: 15, delay, opacity: { duration: .18, delay } }
      : { duration: .4, ease: [.4, 0, 1, 1], opacity: { duration: .3, delay: .1 } }}>
    <defs>
      <linearGradient id={`${id}-tint`} x1="0" y1="0" x2="0" y2="1">
        <stop offset="0" stopColor="#2b2c31" /><stop offset="1" stopColor="#0b0b0c" />
      </linearGradient>
      <clipPath id={`${id}-lens`}><path d={LENS} /></clipPath>
    </defs>
    <path className="scene-glasses-cut is-arm" d={ARMS} />
    <path className="scene-glasses-frame is-arm" d={ARMS} />
    <path className="scene-glasses-cut" d={LENS} />
    <path d={LENS} fill={`url(#${id}-tint)`} fillOpacity=".9" />
    <g clipPath={`url(#${id}-lens)`}>
      <path d="M22 74L46 36" stroke="#fff" strokeOpacity=".16" strokeWidth="12" />
      <path d="M50 74L66 36" stroke="#fff" strokeOpacity=".09" strokeWidth="5" />
    </g>
    <path className="scene-glasses-frame" d={LENS} />
    <path d="M22 50Q25 44 32 43" fill="none" stroke="#fff" strokeOpacity=".85" strokeWidth="3" strokeLinecap="round" />
    <path className="scene-glasses-frame is-bar" d={BAR} />
  </motion.svg>;
}
