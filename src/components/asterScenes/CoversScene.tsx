import { motion } from "motion/react";
import type { CSSProperties, ReactNode } from "react";
import { BOX, useDirect, useLoop, useSweep, type SceneProps } from "./director";

/** Little pictures inside the frames, so they read as artwork and not as empty boxes. */
const ART: ReactNode[] = [
  <path key="m" d="M-12 14L-3 2L3 9L7 4L12 14" />,
  <><circle cx="0" cy="-2" r="7" /><path d="M-12 14H12" /></>,
  <path d="M0-10L3 -3L10-3L4.5 1.5L7 9L0 4.5L-7 9L-4.5 1.5L-10-3L-3-3Z" />,
  <><path d="M-11 12L0-10L11 12Z" /></>,
  <><circle cx="-4" cy="2" r="5" /><circle cx="5" cy="-4" r="4" /><path d="M-12 14H12" /></>,
];

const FRAMES = 6;
const PERIOD = 9600;

/**
 * SteamGridDB: covers glide past under Aster, left to right of the screen's reading order
 * (they come in on the right), and the eye follows each one across, then darts back for the next.
 */
export function CoversScene({ reduced }: SceneProps) {
  const sweep = useSweep(PERIOD / FRAMES, reduced, 140);
  // Follow the cover from right to left, with a quick look back right at the end of each pass.
  const x = reduced ? 0 : sweep < .88 ? .95 - 1.9 * (sweep / .88) : .95;
  useDirect({ mood: "look", look: { x: Number(x.toFixed(2)), y: .9 } });
  return <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
    {Array.from({ length: FRAMES }, (_, i) => <g key={i} className={reduced ? "scene-cover is-still" : "scene-cover"}
      style={{ "--i": i, "--period": PERIOD + "ms", "--n": FRAMES } as CSSProperties}>
      <rect className="scene-paper" x="-17" y="0" width="34" height="50" rx="6" />
      <g className="scene-stroke is-thin" transform="translate(0 25)">{ART[i % ART.length]}</g>
    </g>)}
  </svg>;
}

/**
 * iiDB, the game database: a small grid of cards fills in one by one, as records arriving;
 * Aster checks each as it lands, then the grid clears and starts over.
 */
const CELLS = [[-34, 0], [0, 0], [34, 0], [-34, 34], [0, 34], [34, 34]] as const;

export function CatalogScene({ reduced }: SceneProps) {
  const phase = useLoop([700, 700, 700, 700, 700, 700, 1500, 600], reduced, 6);
  const filled = reduced ? CELLS.length : Math.min(phase + 1, CELLS.length);
  const clearing = phase === 7;
  const done = phase === 6;
  const cell = CELLS[Math.min(filled - 1, CELLS.length - 1)];
  useDirect(done ? { mood: "happy" } : { mood: "look", look: { x: cell[0] / 40, y: cell[1] ? 1 : .75 } });
  return <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
    <g transform="translate(52 118)">
      {CELLS.map(([cx, cy], i) => <g key={i} transform={`translate(${cx} ${cy})`}>
        <rect className="scene-ghost" x="-14" y="-12" width="28" height="26" rx="5" />
        <motion.g initial={false} animate={{ opacity: i < filled && !clearing ? 1 : 0, scale: i < filled && !clearing ? 1 : .6 }}
          transition={reduced ? { duration: 0 } : { type: "spring", stiffness: 380, damping: 22 }}>
          <rect className="scene-paper" x="-14" y="-12" width="28" height="26" rx="5" />
          <path className="scene-stroke is-thin" d="M-8-4H8M-8 2H4M-8 8H1" />
        </motion.g>
      </g>)}
    </g>
  </svg>;
}
