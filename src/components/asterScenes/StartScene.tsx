import { useEffect, useRef, useState } from "react";
import { motion } from "motion/react";
import { eyeSound } from "../../sound";
import { BOX, useDirect, type EyePose, type SceneProps } from "./director";

/**
 * Startup mode. Desktop Mode: a keyboard and a mouse on the desk in front of Aster; it types a few
 * keys, then follows the mouse with its eye and clicks. Gaming Mode: Aster holds a gamepad up in
 * front of itself, presses a couple of buttons, feels it rumble and smiles. When the choice under
 * focus changes, the objects swap in a crossfade, the new ones coming in with a small bounce.
 *
 * Solid like Aster: every object is a filled silhouette in ink, keys, buttons and seams cut out
 * in the page colour, a thin gap in the page colour where it lies over the letter. Light is the
 * accent. Drawn in front of the eye, in the monogram's units; at most the lower part of the eye
 * is ever covered (pupil centre 53.8 56, reach 17.5 × 20).
 */
type Mode = "desktop" | "gaming";

/* ---- Desktop: keyboard and mouse ------------------------------------------------------------- */
// The keyboard: three rows on one pitch, the middle one staggered by half a key, as on a real one;
// the bottom row is two keys, the space bar, two keys. Its top edge rests on the bowl of the «a»,
// below the counter, so the whole eye stays clear.
const KEY = 5.6;
const PITCH = 8.4;
const PAD_IN = 5;
const KB = { x: -7, y: 95, width: 10 * PITCH - (PITCH - KEY) + 2 * PAD_IN, height: 3 * PITCH - (PITCH - KEY) + 2 * PAD_IN };
type Key = { x: number; y: number; w: number };
const KEYS: Key[] = [
  ...Array.from({ length: 10 }, (_, i) => ({ x: KB.x + PAD_IN + i * PITCH, y: KB.y + PAD_IN, w: KEY })),
  ...Array.from({ length: 9 }, (_, i) => ({ x: KB.x + PAD_IN + PITCH / 2 + i * PITCH, y: KB.y + PAD_IN + PITCH, w: KEY })),
  ...[0, 1, 8, 9].map((i) => ({ x: KB.x + PAD_IN + i * PITCH, y: KB.y + PAD_IN + 2 * PITCH, w: KEY })),
  { x: KB.x + PAD_IN + 2 * PITCH, y: KB.y + PAD_IN + 2 * PITCH, w: 5 * PITCH + KEY },
];
const KEYBOARD = `M${KB.x + 4} ${KB.y}H${KB.x + KB.width - 4}Q${KB.x + KB.width} ${KB.y} ${KB.x + KB.width} ${KB.y + 4}`
  + `V${KB.y + KB.height - 4}Q${KB.x + KB.width} ${KB.y + KB.height} ${KB.x + KB.width - 4} ${KB.y + KB.height}`
  + `H${KB.x + 4}Q${KB.x} ${KB.y + KB.height} ${KB.x} ${KB.y + KB.height - 4}V${KB.y + 4}Q${KB.x} ${KB.y} ${KB.x + 4} ${KB.y}Z`;

// The mouse, seen from above, drawn around its own centre: a rounded body a little narrower at
// the front, the two buttons split by a seam, the wheel between them.
const MOUSE = { x: KB.x + KB.width + 13.5, y: KB.y + KB.height / 2 };
const MOUSE_BODY = "M-8.5 -3C-8.5 -10.5 -5 -14.5 0 -14.5C5 -14.5 8.5 -10.5 8.5 -3V4.5C8.5 11 5 14.5 0 14.5C-5 14.5 -8.5 11 -8.5 4.5Z";
const MOUSE_LEFT = "M-8.5 -3C-8.5 -10.5 -5 -14.5 0 -14.5V-3Z";

// One loop at the desk: a look at the keys, four keys typed, then the mouse moves, clicks,
// moves again, clicks, and Aster is pleased.
type DeskBeat = { kind: "see" } | { kind: "type"; key: number } | { kind: "move"; to: number } | { kind: "click"; at: number } | { kind: "happy" };
const DESK: DeskBeat[] = [
  { kind: "see" }, { kind: "type", key: 2 }, { kind: "type", key: 13 }, { kind: "type", key: 6 }, { kind: "type", key: 22 },
  { kind: "move", to: 1 }, { kind: "click", at: 1 }, { kind: "move", to: 2 }, { kind: "click", at: 2 }, { kind: "move", to: 0 }, { kind: "happy" },
];
const DESK_MS = DESK.map((b) => b.kind === "see" ? 800 : b.kind === "type" ? 270 : b.kind === "move" ? 760 : b.kind === "click" ? 520 : 1000);
/** Where the mouse glides on the desk (offsets from its rest place). */
const SPOTS = [{ x: 0, y: 0 }, { x: -3, y: -4 }, { x: 5, y: 3 }];

/* ---- Gaming: the gamepad --------------------------------------------------------------------- */
// A pad held up in front of the lower half of the «a»: a wide body, two grips going down and out,
// the d-pad on the left, four face buttons on the right, two small pills and the home button in
// the middle. Drawn around its own top centre, then placed.
// A little lower than first drawn, so Aster stands higher over it; and narrower (4/5 of the width).
const PAD_AT = { x: 52, y: 84 };
const PAD = "M-27.2 0H27.2C35.2 0 39.6 4 41.2 13L44.8 34C46 42 42.4 47 37.2 47C33.2 47 30.8 44.5 28.8 40L24.8 31.5C24 30 22.88 29.4 21.6 29.4H-21.6C-22.88 29.4 -24 30 -24.8 31.5L-28.8 40C-30.8 44.5 -33.2 47 -37.2 47C-42.4 47 -46 42 -44.8 34L-41.2 13C-39.6 4 -35.2 0 -27.2 0Z";
const DPAD = { x: -25, y: 15 };
const FACE = { x: 25, y: 15 };
const BUTTONS = [
  { id: "y", dx: 0, dy: -6.4 }, { id: "b", dx: 6.4, dy: 0 }, { id: "a", dx: 0, dy: 6.4 }, { id: "x", dx: -6.4, dy: 0 },
] as const;
type PadBeat = { kind: "hold" | "rumble" | "happy" | "rest" } | { kind: "press"; button: "a" | "b" | "x" | "y" };
const PADS: PadBeat[] = [
  { kind: "hold" }, { kind: "press", button: "a" }, { kind: "rest" }, { kind: "press", button: "b" }, { kind: "rest" },
  { kind: "press", button: "y" }, { kind: "rest" }, { kind: "rumble" }, { kind: "happy" },
];
const PAD_MS = PADS.map((b) => b.kind === "hold" ? 900 : b.kind === "press" ? 280 : b.kind === "rest" ? 160 : b.kind === "rumble" ? 820 : 1100);


/** Walks a list of phase lengths in a loop; starts over whenever `key` changes. Reduced: `still`. */
function useCycle(lengths: readonly number[], reduced: boolean, still: number, key: string) {
  const [phase, setPhase] = useState(reduced ? still : 0);
  const ref = useRef(lengths);
  ref.current = lengths;
  useEffect(() => {
    if (reduced) { setPhase(still); return; }
    let current = 0;
    setPhase(0);
    let timer = 0;
    const next = () => {
      current = (current + 1) % ref.current.length;
      setPhase(current);
      timer = window.setTimeout(next, ref.current[current]);
    };
    timer = window.setTimeout(next, ref.current[0]);
    return () => window.clearTimeout(timer);
  }, [reduced, still, key]);
  return phase;
}

/** Each set of objects comes in with a small bounce and goes out with a quick fade. */
function Swap({ on, reduced, origin, children }: { on: boolean; reduced: boolean; origin: { x: number; y: number }; children: React.ReactNode }) {
  return <motion.g style={{ transformBox: "view-box", originX: `${origin.x}px`, originY: `${origin.y}px` }}
    initial={reduced ? false : { opacity: 0, y: 10, scale: .92 }}
    animate={{ opacity: on ? 1 : 0, y: on ? 0 : 6, scale: on ? 1 : .94 }}
    transition={reduced ? { duration: .2 } : on
      ? { type: "spring", stiffness: 380, damping: 15, delay: .12, opacity: { duration: .22, delay: .12 } }
      : { duration: .2, ease: [.4, 0, 1, 1] }}>
    {children}
  </motion.g>;
}

/** Where the eye rests on the screen: mostly near the centre with a slight drift, now and then a
 *  quick glance to a side or a corner (held a moment), never fixed like a stare. */
const GLANCES = [
  { x: -.55, y: -.45 }, { x: .55, y: -.45 }, { x: -.6, y: .35 }, { x: .6, y: .35 },
  { x: -.6, y: 0 }, { x: .6, y: 0 }, { x: 0, y: -.5 }, { x: 0, y: .45 },
] as const;
function useScreenGlances(reduced: boolean, mode: Mode) {
  const [look, setLook] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  useEffect(() => {
    if (reduced) { setLook({ x: 0, y: 0 }); return; }
    let timer = 0;
    let away = false;
    const next = () => {
      if (away) {
        // Back towards the centre, a little off it.
        away = false;
        setLook({ x: (Math.random() - .5) * .22, y: (Math.random() - .5) * .18 });
        timer = window.setTimeout(next, 1400 + Math.random() * 2200);
      } else if (Math.random() < .45) {
        away = true;
        setLook({ ...GLANCES[Math.floor(Math.random() * GLANCES.length)] });
        timer = window.setTimeout(next, 450 + Math.random() * 650);
      } else {
        // A small drift around the centre.
        setLook({ x: (Math.random() - .5) * .26, y: (Math.random() - .5) * .2 });
        timer = window.setTimeout(next, 900 + Math.random() * 1500);
      }
    };
    timer = window.setTimeout(next, 900);
    return () => window.clearTimeout(timer);
  }, [reduced, mode]);
  return look;
}

export function StartScene({ reduced, mode }: SceneProps & { mode: Mode }) {
  const desktop = mode === "desktop";
  // Desktop holds still on the mouse, Gaming on the pad held up.
  const phase = useCycle(desktop ? DESK_MS : PAD_MS, reduced, 0, mode);
  const desk = desktop ? DESK[phase] ?? DESK[0] : DESK[0];
  const pad = desktop ? PADS[0] : PADS[phase] ?? PADS[0];

  // Where the mouse is: it glides between spots and stays where it last went.
  const spot = (() => {
    if (!desktop) return SPOTS[0];
    for (let i = phase; i >= 0; i--) {
      const b = DESK[i];
      if (b.kind === "move") return SPOTS[b.to];
      if (b.kind === "click") return SPOTS[b.at];
    }
    return SPOTS[0];
  })();
  const clicking = desktop && desk.kind === "click" && !reduced;
  const typed = desktop && desk.kind === "type" && !reduced ? desk.key : -1;
  const pressed = !desktop && pad.kind === "press" && !reduced ? pad.button : null;
  const rumbling = !desktop && pad.kind === "rumble" && !reduced;

  // A breath of air when the choice changes; nothing else makes a sound.
  const first = useRef(true);
  useEffect(() => {
    if (first.current) { first.current = false; return; }
    if (!reduced) eyeSound.glance();
  }, [mode, reduced]);

  const mouseAt = { x: MOUSE.x + spot.x, y: MOUSE.y + spot.y };
  // Both modes: Aster plays with its eyes on the screen (straight at the person using Aster),
  // never down at the keys, the mouse or the buttons. The gaze rests near the centre and now and
  // then glances away a little, as anyone does at a screen: the health bar in a corner, a menu
  // at the side, the map, then back to the middle.
  const glance = useScreenGlances(reduced, mode);
  const pose: EyePose = reduced ? { mood: "look", look: { x: 0, y: 0 } }
    : !desktop && rumbling ? { mood: "squint" }
    : (desktop ? desk.kind === "happy" : pad.kind === "happy") ? { mood: "happy" }
    : { mood: "look", look: glance };
  useDirect(pose);

  return <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
    {/* Desktop Mode: the keyboard and the mouse. */}
    <Swap on={desktop} reduced={reduced} origin={{ x: 52, y: KB.y + KB.height }}>
      <path className="scene-gap" d={KEYBOARD} />
      <path className="scene-solid" d={KEYBOARD} />
      {KEYS.map((k, i) => <rect key={i} className="scene-cut-fill" x={k.x} y={k.y} width={k.w} height={KEY} rx="1.2" />)}
      {KEYS.map((k, i) => <motion.rect key={"lit" + i} className="scene-light" x={k.x} y={k.y} width={k.w} height={KEY} rx="1.2"
        initial={false} animate={{ opacity: typed === i ? 1 : 0 }} transition={{ duration: typed === i ? .05 : .22 }} />)}
      <motion.g initial={false} animate={{ x: mouseAt.x, y: mouseAt.y }}
        transition={reduced ? { duration: 0 } : { type: "spring", stiffness: 140, damping: 18 }}>
        <motion.g initial={false} animate={{ scale: clicking ? .93 : 1 }}
          transition={clicking ? { duration: .07 } : { type: "spring", stiffness: 500, damping: 18 }}>
          <path className="scene-gap" d={MOUSE_BODY} />
          <path className="scene-solid" d={MOUSE_BODY} />
          <motion.path className="scene-light" d={MOUSE_LEFT} initial={false}
            animate={{ opacity: clicking ? 1 : 0 }} transition={{ duration: clicking ? .05 : .3 }} />
          <path className="scene-cut" d="M-8.5 -3H8.5M0 -14.5V-3" />
          <rect className="scene-cut-fill" x="-1.8" y="-11.8" width="3.6" height="6.2" rx="1.8" />
        </motion.g>
      </motion.g>
    </Swap>

    {/* Gaming Mode: the pad, held up in front of the «a». */}
    <Swap on={!desktop} reduced={reduced} origin={{ x: PAD_AT.x, y: PAD_AT.y + 40 }}>
      <motion.g initial={false}
        animate={rumbling ? { x: [0, -1.3, 1.3, -1.1, 1.1, -.8, .8, -.4, 0], rotate: [0, -.8, .8, -.6, .6, -.3, .3, 0, 0] } : { x: 0, rotate: 0 }}
        transition={rumbling ? { duration: .62, ease: "linear" } : { duration: .2 }}
        style={{ transformBox: "view-box", originX: `${PAD_AT.x}px`, originY: `${PAD_AT.y + 20}px` }}>
        <g transform={`translate(${PAD_AT.x} ${PAD_AT.y})`}>
          <path className="scene-gap" d={PAD} />
          <path className="scene-solid" d={PAD} />
          {/* D-pad: a plus cut out of the body. */}
          <path className="scene-cut-fill" d={`M${DPAD.x - 2.2} ${DPAD.y - 7.8}h4.4v5.6h5.6v4.4h-5.6v5.6h-4.4v-5.6h-5.6v-4.4h5.6z`} />
          {/* Face buttons: four holes; the one pressed lights up. */}
          {BUTTONS.map(({ id, dx, dy }) => <g key={id}>
            <circle className="scene-cut-fill" cx={FACE.x + dx} cy={FACE.y + dy} r="3.2" />
            <motion.circle className="scene-light" cx={FACE.x + dx} cy={FACE.y + dy} r="3.2" initial={false}
              animate={{ opacity: pressed === id ? 1 : 0 }} transition={{ duration: pressed === id ? .05 : .25 }} />
          </g>)}
          {/* View and menu, and the home button that glows while the pad rumbles. */}
          <rect className="scene-cut-fill" x="-11.5" y="15" width="6" height="2.6" rx="1.3" />
          <rect className="scene-cut-fill" x="5.5" y="15" width="6" height="2.6" rx="1.3" />
          <circle className="scene-cut-fill" cx="0" cy="7.4" r="3.4" />
          <motion.circle className="scene-light" cx="0" cy="7.4" r="3.4" initial={false}
            animate={{ opacity: rumbling ? [0, 1, .45, 1, .45, 1] : 0 }}
            transition={rumbling ? { duration: .8, times: [0, .12, .35, .55, .78, 1] } : { duration: .3 }} />
        </g>
      </motion.g>
    </Swap>
  </svg>;
}
