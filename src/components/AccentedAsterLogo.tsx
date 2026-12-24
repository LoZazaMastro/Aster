import { AnimatePresence, motion } from "motion/react";
import { MONOGRAM_BOX } from "../brandMark";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { AsterEye, useMascotReducedMotion, type EyeLook, type EyeMood } from "./AsterEye";
import "./accented-aster-logo.css";

/** How long the smile stays before melting back (the intro's solo, HomeIntro.tsx). */
const SMILE_HOLD_MS = 900;
/** Length of the nod in accented-aster-logo.css: two beats (left, right), about 108 BPM. */
const NOD_SECONDS = 1.11;

// Keep the current phase when the next track changes tempo.
const nodRate = (bpm: number | null | undefined) => bpm && bpm >= 30 && bpm <= 300 ? NOD_SECONDS * bpm / 120 : 1;

type Beat = [mood: EyeMood, ms: number, look?: EyeLook];
const L = (x: number, y: number): EyeLook => ({ x, y });
/**
 * Small things the mark does now and then: each one ends with the eye back at rest, looking ahead.
 * Picked at random, never the same twice in a row.
 */
const GESTURES: Beat[][] = [
  [["closed", 130]],
  [["closed", 110], ["look", 120, L(0, 0)], ["closed", 110]],
  [["sleepy", 700], ["closed", 500], ["surprised", 260]],
  [["look", 900, L(-1, 0)]],
  [["look", 900, L(1, 0)]],
  [["look", 800, L(0, -1)]],
  [["look", 800, L(0, .9)]],
  [["look", 450, L(-.9, -.1)], ["look", 450, L(.9, -.1)], ["look", 300, L(0, 0)]],
  [["happy", 1100]],
  [["surprised", 600]],
  [["thinking", 1500]],
  [["yes", 1300]],
  [["no", 900]],
  [["look", 260, L(-.8, -.7)], ["look", 260, L(0, -.95)], ["look", 260, L(.8, -.7)], ["closed", 120]],
  [["look", 1600, L(1, -.2)], ["closed", 110]],
  [["squint", 1000], ["look", 200, L(0, 0)]],
  [["look", 1200, L(1, -.9)], ["happy", 500]],
  [["sleepy", 1400], ["closed", 130]],
  [["surprised", 300], ["happy", 900]],
  [["look", 700, L(-.4, .8)], ["look", 500, L(.5, .8)], ["thinking", 700]],
];

/**
 * The Aster monogram: the «a» with its dot of light in the accent colour.
 * Still by default; with `gestures`, about every half minute it does one small thing and comes back to rest.
 * `alive` lets the eye look around freely (splash screens).
 */
export function AccentedAsterLogo({ accent, alt, className, alive = false, gestures = false, smile = 0, gaze = null, listening = false, bpm, beat: heard }: {
  accent: string; alt: string; className?: string; large?: boolean; alive?: boolean; gestures?: boolean;
  /** Music is playing: Aster puts headphones on and nods to the beat; they come off, fading, on pause. */
  listening?: boolean;
  bpm?: number | null;
  /** The beat found in the music itself: its tempo, and a moment at which a beat fell. The head lands on it. */
  beat?: { bpm: number; at: number } | null;
  /** Each new value makes the eye smile once (the Home composing itself after setup). */
  smile?: number;
  /** Set, the eye looks there and nowhere else (the Home composing itself: each piece as it comes in). */
  gaze?: EyeLook | null;
}) {
  const reduced = useMascotReducedMotion();
  const [beat, setBeat] = useState<Beat | null>(null);
  // The smile grows (~0.5 s), holds, and melts back to rest (~0.5 s): the lids morph slowly both ways.
  const [smiling, setSmiling] = useState<"in" | "out" | null>(null);
  useEffect(() => {
    if (!smile || reduced) return;
    setSmiling("in");
    // Held long enough to be seen: it is the moment of the intro people should notice.
    const out = window.setTimeout(() => setSmiling("out"), SMILE_HOLD_MS);
    const done = window.setTimeout(() => setSmiling(null), SMILE_HOLD_MS + 560);
    return () => { window.clearTimeout(out); window.clearTimeout(done); setSmiling(null); };
  }, [smile, reduced]);
  useEffect(() => {
    if (!gestures || alive || reduced || listening) return;
    const timers: number[] = [];
    let last = -1;
    const later = (run: () => void, ms: number) => { timers.push(window.setTimeout(run, ms)); };
    const schedule = () => later(play, 22000 + Math.random() * 16000);
    const play = () => {
      if (document.hidden) return schedule();
      let pick = Math.floor(Math.random() * GESTURES.length);
      if (pick === last) pick = (pick + 1) % GESTURES.length;
      last = pick;
      const steps = GESTURES[pick];
      let at = 0;
      timers.length = 0;
      steps.forEach((step) => { const start = at; later(() => setBeat(step), start); at += step[1]; });
      later(() => { setBeat(null); schedule(); }, at);
    };
    schedule();
    return () => { timers.forEach((id) => window.clearTimeout(id)); setBeat(null); };
  }, [gestures, alive, reduced, listening]);
  // Listening, like the mascot that waits for Spotify: mostly enjoying the beat, every few bars a look up at the notes.
  const [glance, setGlance] = useState(false);
  useEffect(() => {
    if (!listening || reduced) { setGlance(false); return; }
    let timer = 0;
    const loop = (looking: boolean) => {
      setGlance(looking);
      timer = window.setTimeout(() => loop(!looking), looking ? 900 : 2200 + Math.random() * 1400);
    };
    timer = window.setTimeout(() => loop(true), 1600);
    return () => window.clearTimeout(timer);
  }, [listening, reduced]);
  const mood: EyeMood = reduced ? (listening ? "happy" : "look") : smiling === "in" ? "smile" : gaze ? "look" : alive ? "idle"
    : listening ? (glance ? "look" : "happy") : beat?.[0] ?? "look";
  const look = reduced ? undefined : gaze ?? (listening && glance ? L(.55, -.7) : beat?.[2] ?? L(0, 0));
  const head = useRef<HTMLSpanElement>(null);
  const tempo = useRef<{ bpm: number; doubts: number } | null>(null);
  const nodding = listening && !reduced;
  useLayoutEffect(() => {
    if (!nodding) return;
    const nod = head.current?.getAnimations().find((run) => run instanceof CSSAnimation && run.animationName === "aster-listening-nod");
    if (!nod) return;
    if (!heard) { tempo.current = null; nod.updatePlaybackRate(nodRate(bpm)); return; }
    // Andrea, 23 Dec: «l'animazione va a scatti, si riprende». The nod was moved to the beat by jumping, at
    // every reading. Now it is never moved: it only runs a little faster or slower until it lands on the beat,
    // as a dancer catches up, and a reading that disagrees with the last ones does not change its pace at once.
    const held = tempo.current;
    if (!held || Math.abs(heard.bpm / held.bpm - 1) < .06) tempo.current = { bpm: held ? held.bpm * .7 + heard.bpm * .3 : heard.bpm, doubts: 0 };
    else if (++held.doubts >= 3) tempo.current = { bpm: heard.bpm, doubts: 0 };
    const pace = nodRate(tempo.current!.bpm);
    // The head is at its lowest at 18% and at 68% of the nod: the nearer of the two is brought onto the beat.
    const length = NOD_SECONDS * 1000;
    const beats = (performance.now() - heard.at) / (60000 / heard.bpm);
    const wanted = ((beats % 2 + 2) % 2 / 2 + .18) % 1;
    const shown = (Number(nod.currentTime ?? 0) % length + length) % length / length;
    const off = ((wanted - shown) % .5 + .75) % .5 - .25;
    // What is missing is made up in about a second, and never by more than an eighth of the pace.
    nod.updatePlaybackRate(pace * (1 + Math.max(-.125, Math.min(.125, off * NOD_SECONDS))));
    // With no newer reading the catching up has done its work: the nod goes on at the song's own pace.
    const settle = window.setTimeout(() => nod.updatePlaybackRate(pace), 1000);
    return () => window.clearTimeout(settle);
  }, [nodding, bpm, heard]);
  const { width, height } = MONOGRAM_BOX;
  return <span className={`accented-aster-logo${listening && !reduced ? " is-listening" : ""}${className ? ` ${className}` : ""}`}
    role={alt ? "img" : undefined} aria-label={alt || undefined} aria-hidden={alt ? undefined : true}>
    {/* The left and right nods each take one beat. */}
    <span ref={head} className="accented-aster-logo-head">
      <AsterEye mood={mood} look={look} dot={accent} blinking={alive} softLids={!!smiling} />
      <AnimatePresence>
        {listening && <motion.svg key="phones" className="accented-aster-logo-phones" viewBox={`-20 -22 ${width + 40} ${height + 30}`}
          aria-hidden="true" initial={{ opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: -4 }}
          transition={{ duration: .32, ease: "easeOut" }}>
          <path className="accented-aster-logo-band" d={`M-8 62C-8 -6 ${width + 8} -6 ${width + 8} 62`} />
          <rect className="accented-aster-logo-cup" x={-17} y={46} width={17} height={36} rx={7} />
          <rect className="accented-aster-logo-cup" x={width} y={46} width={17} height={36} rx={7} />
          <rect className="accented-aster-logo-cushion" x={-3} y={50} width={5} height={28} rx={2.5} style={{ fill: accent }} />
          <rect className="accented-aster-logo-cushion" x={width - 2} y={50} width={5} height={28} rx={2.5} style={{ fill: accent }} />
        </motion.svg>}
      </AnimatePresence>
    </span>
  </span>;
}
