import { motion } from "motion/react";
import type { CSSProperties } from "react";
import { Sunglasses } from "./Sunglasses";
import { BOX, useDirect, useLoop, type EyePose, type SceneProps } from "./director";

/**
 * Weather: Aster opens its umbrella and the rain comes down from the top of the screen.
 * The rain stops, Aster looks up and closes the umbrella; the sun comes out and on go the
 * sunglasses. Then clouds again: glasses off, umbrella open. Loop.
 *
 * The rain layer reaches the top of the screen: the host sets --guide-y (the eye's top, in px
 * from the top of the screen) and --eye-h (the eye's height), and the layer fades in below the top bar.
 */
const PHASES = [900, 3800, 1100, 800, 900, 3600, 1000] as const;
const P = { Open: 0, Rain: 1, Stop: 2, Close: 3, Sun: 4, Shades: 5, Clouds: 6 } as const;

const POSES: EyePose[] = [
  /* open */ { mood: "look", look: { x: -.25, y: -.9 } },
  /* rain */ { mood: "idle" },
  /* stop */ { mood: "look", look: { x: .35, y: -1 } },
  /* close */ { mood: "look", look: { x: .5, y: -.9 } },
  /* sun */ { mood: "squint" },
  /* shades */ { mood: "happy" },
  /* clouds */ { mood: "look", look: { x: -.3, y: -1 } },
];

// The canopy's top edge in the monogram's units, sampled once: drops over it stop on it.
// (Canopy: local y = -55·(1 − (x/75)²), then rotate −15° and move to 77.5, −58.)
const CANOPY = (() => {
  const a = -15 * Math.PI / 180;
  const points: { x: number; y: number }[] = [];
  for (let lx = -75; lx <= 75; lx += 1) {
    const ly = -55 * (1 - (lx / 75) ** 2);
    points.push({ x: 77.5 + lx * Math.cos(a) - ly * Math.sin(a), y: -58 + lx * Math.sin(a) + ly * Math.cos(a) });
  }
  return points;
})();
const canopyAt = (x: number) => {
  let best: { x: number; y: number } | null = null;
  for (const p of CANOPY) if (Math.abs(p.x - x) < 1.2 && (!best || p.y < best.y)) best = p;
  return best?.y;
};

// Drops: x in % of the rain layer, which spans 3.4 eye widths (the eye from 35.3% to 64.7%).
const DROPS = Array.from({ length: 34 }, (_, i) => {
  const x = (i * 29.3 + 7) % 100;
  const stop = canopyAt(-124.8 + x / 100 * 353.6);
  return { x, stop: stop === undefined ? null : stop / 107.6, d: .62 + ((i * 7) % 5) * .07, delay: -((i * .37) % 1.2) };
});

export function WeatherScene({ reduced }: SceneProps) {
  const phase = useLoop(PHASES, reduced, P.Rain);
  useDirect(POSES[phase]);
  const umbrella = phase === P.Open || phase === P.Rain || phase === P.Stop || phase === P.Close;
  const open = phase === P.Open || phase === P.Rain || phase === P.Stop;
  const raining = phase === P.Open || phase === P.Rain;
  const sunny = phase === P.Sun || phase === P.Shades;
  const shades = phase === P.Shades;
  const t = (duration: number) => reduced ? { duration: 0 } : { duration, ease: [.2, .8, .2, 1] as const };

  return <>
    <motion.div className={`scene-rain${reduced ? " is-still" : ""}`} aria-hidden="true" initial={false}
      animate={{ opacity: raining ? 1 : 0 }} transition={t(raining ? .7 : 1)}>
      {DROPS.map((drop, i) => <i key={i} className={drop.stop !== null ? "is-canopy" : ""}
        style={{ left: drop.x + "%", "--d": drop.d + "s", "--delay": drop.delay + "s", "--stop": drop.stop ?? 0, "--k": ((i * .618) % 1).toFixed(2) } as CSSProperties} />)}
    </motion.div>
    <svg className="scene-layer is-back" viewBox={BOX} aria-hidden="true">
      {/* The sun rises behind Aster, top right, its rays turning slowly. */}
      <motion.g initial={false} animate={{ opacity: sunny ? 1 : 0, y: sunny ? 0 : 26 }} transition={t(sunny ? .8 : .6)}>
        <g transform="translate(150 -46)">
          <g className={reduced ? "" : "scene-spin"}>
            {Array.from({ length: 8 }, (_, i) => <line key={i} className="scene-stroke" x1="0" y1="-22" x2="0" y2="-29"
              transform={`rotate(${i * 45})`} />)}
          </g>
          <circle className="scene-ink" r="15" />
        </g>
      </motion.g>
    </svg>
    <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
      {/* The umbrella's handle rests on the top of the stem; the canopy leans over the eye. */}
      {/* The tilt is on the outer group, so moving along y moves along the umbrella's own shaft:
          away it slides down the way it leans, fading; once hidden it waits up the shaft for the
          next opening. (rotate about the handle top = the former translate(77.5 -58) rotate(-15).) */}
      <g transform="rotate(-15 77.5 -58)">
      <motion.g initial={false}
        animate={umbrella ? { opacity: 1, y: 0 } : { opacity: 0, y: 27, transitionEnd: { y: -18 } }}
        transition={t(umbrella ? .35 : .5)}>
        <g transform="translate(77.5 -58)">
          <path className="scene-stroke" d="M0 0V58q0 7-7 7q-6 0-6-6" />
          <motion.path className="scene-ink" d="M-75 0Q-73-50 0-55Q73-50 75 0Q56-11 37.5 0Q18.75-11 0 0Q-18.75-11-37.5 0Q-56-11-75 0Z"
            style={{ originX: .5, originY: 0 }} initial={false}
            animate={{ scaleX: open ? 1 : .13, scaleY: open ? 1 : 1.12 }}
            transition={reduced ? { duration: 0 } : { type: "spring", stiffness: open ? 220 : 300, damping: open ? 14 : 26 }} />
          <line className="scene-stroke" x1="0" y1="-55" x2="0" y2="-62" />
        </g>
      </motion.g>
      </g>
    </svg>
    <Sunglasses on={shades} reduced={reduced} />
  </>;
}
