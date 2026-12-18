import { useEffect, useRef, useState } from "react";
import type { EyeLook } from "../AsterEye";
import type { RefObject } from "react";
import { BOX, useDirect, type EyePose, type SceneProps } from "./director";

/**
 * Music: Aster wears headphones and is lost in a rock song, the bit of it that leaks out of the
 * cups is all we hear. On every beat that comes out of the cups the whole «a» (letter, eye and
 * headphones) nods down and springs back, harder on the louder hits; every eight beats it goes
 * for a little air-guitar swing. Eyes half shut and enjoying it, now and then closed outright.
 * Small solid notes jump out of the cups on the beat. When another source gets the focus the eye
 * glances over to it, then goes back to the music.
 *
 * Solid like Aster: headband, shells and cushions are filled silhouettes in ink with a thin gap in
 * the page colour, the notes too. In the monogram's units. With reduced motion: no sound, no
 * movement, one still pose.
 */

/** The headband: an arch resting on the top of the «a», from one cup to the other. */
const BAND = (() => {
  const cx = 52, cy = 58, rx = 63, ry = 62, half = 3.5, n = 48;
  const ring = (ax: number, ay: number, from: number, to: number) => Array.from({ length: n + 1 }, (_, i) => {
    const a = from + (to - from) * i / n;
    return `${(cx + ax * Math.cos(a)).toFixed(2)} ${(cy - ay * Math.sin(a)).toFixed(2)}`;
  });
  return `M${[...ring(rx + half, ry + half, -.04, Math.PI + .04), ...ring(rx - half, ry - half, Math.PI + .04, -.04)].join("L")}Z`;
})();
/** A cup: the shell outside, the cushion against the letter. `x` is the band's end. */
const cup = (x: number, side: -1 | 1) => ({
  shell: { x: side < 0 ? x - 8 : x - 5, y: 42, width: 13, height: 32, rx: 6.2 },
  cushion: { x: side < 0 ? x + 3.6 : x - 8.1, y: 45.5, width: 4.5, height: 25, rx: 2.25 },
});
const CUPS = [cup(-11, -1), cup(115, 1)];

/** Notes: an eighth with its flag, or two beamed. Drawn around the head of the first note. */
const EIGHTH = "M2.4 -13.5H4.2C4.6 -10 9.6 -8.6 8.6 -3.2C8 -6.2 6.2 -7.6 4.2 -8.2V-.6H2.4Z";
const PAIR = "M2.4 -13.6L12.4 -16.2V-2.6H10.6V-11.6L4.2 -10V-.6H2.4Z";
type Note = { id: number; side: -1 | 1; pair: boolean; lift: number };
const NOTE_MS = 1500;

/** The eye over sixteen beats, four beats each (beats come about every quarter of a second, so
 *  each look holds for about a second): half shut and enjoying it, happy, half shut, closed. */
const MOODS: EyePose[] = [{ mood: "squint" }, { mood: "happy" }, { mood: "squint" }, { mood: "closed" }];

function NoteShape({ pair }: { pair: boolean }) {
  return <>
    <ellipse className="scene-solid" cx="0" cy="0" rx="3.7" ry="2.8" transform="rotate(-22)" />
    {pair && <ellipse className="scene-solid" cx="10" cy="-2" rx="3.7" ry="2.8" transform="rotate(-22 10 -2)" />}
    <path className="scene-solid" d={pair ? PAIR : EIGHTH} />
  </>;
}

export function MusicScene({ reduced, focus, beatRef }: SceneProps & { focus?: EyeLook; beatRef: RefObject<((strength: number) => void) | null> }) {
  const head = useRef<SVGSVGElement>(null);
  const [beat, setBeat] = useState(0);
  const [notes, setNotes] = useState<Note[]>([]);

  // Subscribe only while the mascot is visible.
  useEffect(() => {
    if (reduced) return;
    const svg = head.current;
    const eye = svg?.closest(".setup-guide-eyebox")?.querySelector<HTMLElement>(":scope > [data-scene-body]") ?? null;
    const bodies = [svg, eye].filter((el): el is SVGSVGElement | HTMLElement => !!el);
    for (const el of bodies) el.style.transformOrigin = "50% 94%";

    // The head on a spring: a beat kicks it down, it comes back softly by itself.
    let y = 0, vy = 0, r = 0, vr = 0, side = 1, count = 0, note = 0;
    let lastFrame = performance.now();
    let lastHeard = 0;
    const timers = new Set<number>();
    const later = (ms: number, fn: () => void) => { const id = window.setTimeout(() => { timers.delete(id); fn(); }, ms); timers.add(id); };
    const spawn = (s: -1 | 1, pair: boolean) => {
      const id = ++note;
      setNotes((list) => [...list.slice(-5), { id, side: s, pair, lift: Math.random() }]);
      later(NOTE_MS, () => setNotes((list) => list.filter((n) => n.id !== id)));
    };
    const hit = (strength: number) => {
      count++;
      const k = Math.max(0, Math.min(1, strength));
      side = -side;
      if (count % 8 === 0) {
        // Air guitar: the head goes back, then a big strum down.
        vy -= 70; vr -= 150;
        later(200, () => { vy += 210; vr += 260; });
        spawn(-1, true); spawn(1, false);
      } else {
        vy += 70 + 80 * k;
        vr += side * (20 + 30 * k);
        // A note every other beat, from one cup then the other.
        if (count % 2 === 0) spawn(count % 4 === 0 ? -1 : 1, k > .75 && count % 6 === 0);
      }
      setBeat(count);
    };
    const onBeat = (strength: number) => { lastHeard = performance.now(); hit(strength); };
    beatRef.current = onBeat;

    // When nothing is heard (sound off, not started yet) Aster keeps nodding to the song in its
    // head: 132 bpm, never exactly on the grid.
    const started = performance.now();
    let pulse = 0;
    const tick = () => {
      const now = performance.now();
      if (now - Math.max(lastHeard, started) > 1100) hit([1, .5, .85, .5][count % 4]);
      pulse = window.setTimeout(tick, 60000 / 132 + (Math.random() * 40 - 20));
    };
    pulse = window.setTimeout(tick, 700);

    let frame = 0;
    const step = (now: number) => {
      const dt = Math.min(.034, (now - lastFrame) / 1000);
      lastFrame = now;
      vy += (-300 * y - 21 * vy) * dt; y += vy * dt;
      vr += (-260 * r - 19 * vr) * dt; r += vr * dt;
      for (const el of bodies) { el.style.translate = `0 ${y.toFixed(3)}%`; el.style.rotate = `${r.toFixed(3)}deg`; }
      frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);

    return () => {
      if (beatRef.current === onBeat) beatRef.current = null;
      cancelAnimationFrame(frame);
      window.clearTimeout(pulse);
      for (const id of timers) window.clearTimeout(id);
      for (const el of bodies) { el.style.translate = ""; el.style.rotate = ""; el.style.transformOrigin = ""; }
      setNotes([]);
    };
  }, [reduced, beatRef]);

  // Another source under focus: a quick look at it, then back to the music.
  const [glance, setGlance] = useState(false);
  const last = useRef(focus ? `${focus.x.toFixed(1)}:${focus.y.toFixed(1)}` : "");
  useEffect(() => {
    const key = focus ? `${focus.x.toFixed(1)}:${focus.y.toFixed(1)}` : "";
    if (key === last.current) return;
    last.current = key;
    if (!focus || reduced) return;
    setGlance(true);
    const timer = window.setTimeout(() => setGlance(false), 1300);
    return () => window.clearTimeout(timer);
  }, [focus, reduced]);

  useDirect(glance && focus ? { mood: "look", look: focus }
    : reduced ? { mood: "happy" }
    : MOODS[Math.floor(beat / 4) % MOODS.length]);

  return <>
    <svg ref={head} className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
      <path className="scene-gap" d={BAND} />
      <path className="scene-solid" d={BAND} />
      {CUPS.map(({ shell, cushion }, i) => <g key={i}>
        <rect className="scene-gap" {...shell} />
        <rect className="scene-solid" {...shell} />
        <rect className="scene-gap" {...cushion} />
        <rect className="scene-solid" {...cushion} />
      </g>)}
    </svg>
    <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
      {reduced
        ? <>
          <g transform="translate(-24 30) rotate(-8)"><NoteShape pair={false} /></g>
          <g transform="translate(120 24) rotate(6)"><NoteShape pair /></g>
        </>
        : notes.map(({ id, side, pair, lift }) => <g key={id} transform={`translate(${side < 0 ? -15 : pair ? 113 : 119} 38)`}>
          <g className="scene-note-pop" style={{ "--dx": `${side * (4 + lift * 5)}px`, "--dy": `${-(34 + lift * 12)}px`, "--rot": `${side * (6 + lift * 10)}deg` } as React.CSSProperties}>
            <NoteShape pair={pair} />
          </g>
        </g>)}
    </svg>
  </>;
}
