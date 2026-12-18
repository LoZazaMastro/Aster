import { motion, useReducedMotion } from "motion/react";
import { useEffect, useState, type CSSProperties } from "react";
import { AsterEye, type EyeLook, type EyeMood } from "../components/AsterEye";
import "../components/asterScenes/scenes.css";
import "./cinema-popcorn.css";

/**
 * Waiting for a film: Aster with a bucket of popcorn. The eye peeks into the bucket, a popcorn comes up
 * beside it, jumps high over the «a» and drops back in; Aster is pleased, two crumbs hop out, and again.
 *
 * Drawn like the other scenes of Aster (asterScenes): solid silhouettes in the ink of the letters, a thin
 * gap in the page colour around each piece, stripes cut out in the page colour, in the monogram's own units
 * (0 0 104 107.6). The stage is wider and taller than the monogram, so the bucket and the jump fit in it.
 * Nothing appears or vanishes at once: the popcorn rises out of the heap and sinks back behind it, the crumbs
 * fade in and out, and the whole stage fades in. With reduced motion it holds one still pose.
 */

/** The box of the scene, in monogram units: the «a» on top, the bucket under it down to y 160. The box is what
 *  lines up with the rest of the page; the jump goes above it (the svg doesn't clip). */
const BOX = { width: 104, height: 160 };
const eyeBox = { left: 0, top: 0, width: "100%", height: `${(107.6 / BOX.height) * 100}%` };

/** The bucket: a striped tub, wider at the top, with a rolled rim. */
const BODY = "M18 110H86L79.4 156.2Q78.8 160 75 160H29Q25.2 160 24.6 156.2Z";
const RIM = "M13 104Q13 100 17 100H87Q91 100 91 104V108Q91 112 87 112H17Q13 112 13 108Z";
/** Stripes cut out of the tub: each narrows toward the bottom, like the tub. */
const STRIPES = [31, 52, 73].map((top) => {
  const bottom = 52 + (top - 52) * .8;
  return `M${top - 4} 113.5H${top + 4}L${bottom + 3.2} 157H${bottom - 3.2}Z`;
});

/** One popcorn: a little cloud of three puffs. Drawn around its own centre. */
function Kernel({ r = 7, turn = 0 }: { r?: number; turn?: number }) {
  const puffs = [[0, 0, r], [-r * .72, r * .28, r * .74], [r * .66, r * .34, r * .7], [r * .1, -r * .62, r * .66]] as const;
  return <g transform={turn ? `rotate(${turn})` : undefined}>
    {puffs.map(([x, y, size], i) => <circle key={`g${i}`} className="scene-gap" cx={x} cy={y} r={size} />)}
    {puffs.map(([x, y, size], i) => <circle key={`s${i}`} className="scene-solid" cx={x} cy={y} r={size} />)}
  </g>;
}

/** The heap over the rim, left to right and back to front: the front ones hide the jumping popcorn. */
const HEAP: { x: number; y: number; r: number; turn: number }[] = [
  { x: 22, y: 98, r: 7, turn: 20 }, { x: 82, y: 98, r: 7, turn: -30 },
  { x: 34, y: 93, r: 8, turn: -10 }, { x: 70, y: 93, r: 8, turn: 40 },
  { x: 52, y: 91.5, r: 8.6, turn: 10 },
  { x: 43, y: 97, r: 7.6, turn: 60 }, { x: 61, y: 97, r: 7.6, turn: -50 },
  { x: 29, y: 101, r: 6.4, turn: 0 }, { x: 75, y: 101, r: 6.4, turn: 30 },
];
/** Where the popcorn that jumps rests in the heap (behind the front kernels). */
const HOME = { x: 52, y: 98 };

type Beat = "peek" | "pick" | "toss" | "fall" | "yum";
const BEATS: Beat[] = ["peek", "pick", "toss", "fall", "yum"];
const PHASES = [1150, 820, 560, 620, 1250];
const EYE: Record<Beat, { mood: EyeMood; look?: EyeLook }> = {
  peek: { mood: "look", look: { x: 0, y: 1 } },
  pick: { mood: "look", look: { x: .8, y: .62 } },
  toss: { mood: "look", look: { x: .15, y: -1 } },
  fall: { mood: "look", look: { x: 0, y: .95 } },
  yum: { mood: "happy" },
};
/** The popcorn's place (offset from HOME) and look on each beat. */
const FLIGHT: Record<Beat, { x: number; y: number; rotate: number; opacity: number; scale: number }> = {
  peek: { x: 0, y: 0, rotate: 0, opacity: 0, scale: .9 },
  pick: { x: 38, y: -16, rotate: -12, opacity: 1, scale: 1 },
  toss: { x: 10, y: -128, rotate: 190, opacity: 1, scale: 1.08 },
  fall: { x: 0, y: 0, rotate: 350, opacity: 0, scale: .95 },
  yum: { x: 0, y: 0, rotate: 360, opacity: 0, scale: .9 },
};

const LOOP = PHASES.reduce((sum, ms) => sum + ms, 0);
/** One clock for every copy: when the loading screen hands over to the player's own, the scene goes on where it was. */
const epoch = performance.now();
function beatAt(now: number) {
  let t = (now - epoch) % LOOP;
  for (let i = 0; i < PHASES.length; i++) {
    if (t < PHASES[i]) return { index: i, left: PHASES[i] - t };
    t -= PHASES[i];
  }
  return { index: 0, left: PHASES[0] };
}
function useBeat(reduced: boolean) {
  const [index, setIndex] = useState(() => reduced ? 1 : beatAt(performance.now()).index);
  useEffect(() => {
    if (reduced) { setIndex(1); return; }
    let timer = 0;
    const next = () => {
      const { index, left } = beatAt(performance.now());
      setIndex(index);
      timer = window.setTimeout(next, left + 4);
    };
    next();
    return () => window.clearTimeout(timer);
  }, [reduced]);
  return BEATS[index];
}

export function CinemaPopcorn({ className = "", style, appear = true }: { className?: string; style?: CSSProperties; appear?: boolean }) {
  const reduced = !!useReducedMotion();
  // Still pose: the popcorn held up beside the eye, Aster happy.
  const beat = useBeat(reduced);
  const eye = reduced ? { mood: "happy" as const } : EYE[beat];
  const flight = FLIGHT[beat];
  const move = reduced ? { duration: 0 }
    : beat === "pick" ? { duration: .62, ease: [.2, .8, .3, 1] as const }
    : beat === "toss" ? { x: { duration: .52, ease: "linear" as const }, y: { duration: .52, ease: [.15, .7, .35, 1] as const },
      rotate: { duration: .52, ease: "linear" as const }, scale: { duration: .4 }, opacity: { duration: .2 } }
    : beat === "fall" ? { x: { duration: .58, ease: "linear" as const }, y: { duration: .58, ease: [.55, 0, .85, .45] as const },
      rotate: { duration: .58, ease: "linear" as const }, scale: { duration: .5 }, opacity: { duration: .2, delay: .4 } }
    // Back to its start out of sight: no turn backwards on screen.
    : { duration: beat === "yum" ? 0 : .3 };
  const landed = beat === "yum" && !reduced;
  return <motion.div className={`cinema-popcorn ${className}`.trim()} style={style} aria-hidden="true"
    initial={appear ? { opacity: 0, scale: .94 } : false} animate={{ opacity: 1, scale: 1 }} transition={{ duration: reduced ? .2 : .5, ease: [.16, 1, .3, 1] }}>
    <div className="cinema-popcorn-eye" style={eyeBox}>
      <AsterEye mood={eye.mood} look={eye.look} />
    </div>
    <svg className="cinema-popcorn-scene" viewBox={`0 0 ${BOX.width} ${BOX.height}`}>
      {/* The popcorn that jumps: behind the heap while it rests, so it rises out of it and sinks back in. */}
      <motion.g initial={false} animate={reduced ? FLIGHT.pick : flight} transition={move}>
        <g transform={`translate(${HOME.x} ${HOME.y})`}><Kernel r={7.4} /></g>
      </motion.g>
      {/* Two crumbs hop out when the popcorn lands. */}
      {[-1, 1].map((side) => <motion.g key={side} initial={false}
        animate={landed ? { x: [0, side * 9, side * 15], y: [0, -16, -6], opacity: [0, 1, 0] } : { x: 0, y: 0, opacity: 0 }}
        transition={landed ? { duration: .9, ease: "easeOut", times: [0, .45, 1], delay: side < 0 ? 0 : .12 } : { duration: 0 }}>
        <g transform={`translate(${52 + side * 24} 94)`}><Kernel r={4.2} turn={side * 30} /></g>
      </motion.g>)}
      {/* The bucket gives a little bounce when the popcorn drops in. */}
      <motion.g initial={false} style={{ originX: .5, originY: 1 }}
        animate={landed ? { scaleY: [1, .955, 1.02, 1], scaleX: [1, 1.025, .99, 1] } : { scaleY: 1, scaleX: 1 }}
        transition={{ duration: .5, ease: "easeOut" }}>
        {HEAP.map(({ x, y, r, turn }, i) => <g key={i} transform={`translate(${x} ${y})`}><Kernel r={r} turn={turn} /></g>)}
        <path className="scene-gap" d={BODY} />
        <path className="scene-solid" d={BODY} />
        {STRIPES.map((d, i) => <path key={i} className="scene-cut-fill" d={d} />)}
        <path className="scene-gap" d={RIM} />
        <path className="scene-solid" d={RIM} />
      </motion.g>
    </svg>
  </motion.div>;
}
