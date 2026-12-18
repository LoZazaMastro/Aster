import { useEffect, useState } from "react";
import { BOX, useDirect, useLoop, type SceneProps } from "./director";

/**
 * News: Aster reads the paper. An open newspaper is held up in front of it; only the top of the
 * «a» shows over the edge, and the pupil reads it like a person does: a line on the left page, back,
 * the next one, then the right page; now and then it raises the eye, surprised by the news, and
 * starts again. The paper itself never moves: no page turns.
 *
 * Solid like Aster: the paper is a filled silhouette in ink, its print cut out in the page colour,
 * the line being read lit in the accent. Drawn in front of the eye, in the monogram's units.
 */
const FOLD = 52;
// Low enough that the eye shows over the top edge while it reads (Dec 1: Aster 30% higher).
const TOP = 78;
const BOTTOM = 132;
const LEFT = -26;
const RIGHT = 130;

// The open paper of the reference icon, drawn solid: two flat pages, square-cornered, dipping into
// a notch at the spine on top. Same footprint as before, so it hides no more of Aster.
const R = 2.2;
const NOTCH = 7;
const SHEET = `M${LEFT + R} ${TOP}H${FOLD - NOTCH}Q${FOLD - 1.5} ${TOP} ${FOLD} ${TOP + 4.5}Q${FOLD + 1.5} ${TOP} ${FOLD + NOTCH} ${TOP}`
  + `H${RIGHT - R}Q${RIGHT} ${TOP} ${RIGHT} ${TOP + R}V${BOTTOM - R}Q${RIGHT} ${BOTTOM} ${RIGHT - R} ${BOTTOM}`
  + `H${LEFT + R}Q${LEFT} ${BOTTOM} ${LEFT} ${BOTTOM - R}V${TOP + R}Q${LEFT} ${TOP} ${LEFT + R} ${TOP}Z`;

/** The print of one page, as in the icon: [kind, x, y, w, h] in page units (0..64 across, rows 6.6 apart). */
type Mark = ["line", number, number, number] | ["box", number, number, number, number];
const ROW = (n: number) => 19 + n * 6.6;
const LEFT_PAGE: Mark[] = [
  ["box", 0, 6.5, 64, 7],
  ["box", 0, ROW(0) - 2.6, 5.2, 5.2], ["line", 9, ROW(0), 21], ["line", 35, ROW(0), 29],
  ["line", 0, ROW(1), 30], ["line", 35, ROW(1), 29],
  ["line", 0, ROW(2), 30], ["box", 35, ROW(2) - 2.6, 5.2, 5.2], ["line", 44, ROW(2), 20],
  ["line", 0, ROW(3), 30], ["line", 35, ROW(3), 29],
  ["line", 0, ROW(4), 30], ["line", 35, ROW(4), 18],
];
const RIGHT_PAGE: Mark[] = [
  ["line", 0, 9, 30], ["line", 35, 9, 29],
  ["line", 0, ROW(0) - 3.5, 30], ["box", 35, ROW(0) - 6, 5.2, 5.2], ["line", 44, ROW(0) - 3.5, 20],
  ["line", 0, ROW(1) - 3.5, 30], ["box", 35, ROW(1) - 6, 29, 15],
  ["box", 0, ROW(2) - 6, 5.2, 5.2], ["line", 9, ROW(2) - 3.5, 21],
  ["line", 0, ROW(3) - 3.5, 30],
  ["box", 0, ROW(4) - 3.2, 64, 6.5],
];

/** One read of the spread: sweeps across the page, a little lower each time, with a reaction
    now and then. */
type Beat = { kind: "sweep"; row: number } | { kind: "happy" | "surprised" };
const SCRIPT: Beat[] = [
  { kind: "sweep", row: 0 }, { kind: "sweep", row: 1 }, { kind: "happy" },
  { kind: "sweep", row: 2 }, { kind: "sweep", row: 3 }, { kind: "surprised" },
  { kind: "sweep", row: 4 }, { kind: "sweep", row: 5 }, { kind: "happy" },
];
const LENGTHS = SCRIPT.map((beat) => beat.kind === "sweep" ? 1100 : 750);

export function NewsScene({ reduced }: SceneProps & { side?: "left" | "right"; quiet?: boolean }) {
  const phase = useLoop(LENGTHS, reduced, 0);
  const beat = SCRIPT[phase];
  // The eye sweeps right to left, then left to right, going down a little every line.
  const sweep = beat.kind === "sweep" ? beat : null;
  const lastRow = SCRIPT.slice(0, phase + 1).reduce((row, b) => b.kind === "sweep" ? b.row : row, 0);
  const y = .3 + lastRow * .13;
  const [from, to] = (sweep ? sweep.row : lastRow) % 2 === 0 ? [.8, -.8] : [-.8, .8];
  const [x, setX] = useState(from);
  useEffect(() => {
    setX(from);
    if (!sweep || reduced) return;
    const timer = window.setTimeout(() => setX(to), 140);
    return () => window.clearTimeout(timer);
  }, [phase, reduced]); // eslint-disable-line react-hooks/exhaustive-deps

  useDirect(beat.kind === "surprised" ? { mood: "surprised", look: { x: 0, y: -.5 } }
    : beat.kind === "happy" ? { mood: "happy" }
    : { mood: "look", look: { x, y } });

  const print = (marks: Mark[], x0: number) => marks.map((mark, n) => mark[0] === "line"
    ? <path key={n} className="scene-cut" d={`M${x0 + mark[1]} ${TOP + mark[2]}h${mark[3]}`} />
    : <rect key={n} className="scene-cut-fill" x={x0 + mark[1]} y={TOP + mark[2]} width={mark[3]} height={mark[4]} rx="1.1" />);

  return <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
    <path className="scene-gap" d={SHEET} />
    <path className="scene-solid" d={SHEET} />
    <path className="scene-cut" d={`M${FOLD} ${TOP + 6}V${BOTTOM - 2}`} />
    {print(LEFT_PAGE, LEFT + 7)}
    {print(RIGHT_PAGE, FOLD + 7)}
  </svg>;
}
