import { useEffect } from "react";
import { motion } from "motion/react";
import { eyeSound } from "../../sound";
import { BOX, useDirect, useLoop, type EyePose, type SceneProps } from "./director";

/**
 * Import from a folder: a filing cabinet in front of Aster, its upper drawer open, folders standing
 * in it, all alike, seen from the front. Each time Aster takes the front folder up, looks it over,
 * is pleased with it and puts it back. Then again.
 *
 * Solid like Aster: cabinet and folders are filled silhouettes in ink, the handles cut out in
 * the page colour, a gap in the page colour around each piece.
 */
const PHASES = [900, 560, 950, 950, 650, 560] as const;
type Beat = "rest" | "lift" | "read1" | "read2" | "happy" | "back";
const BEATS: Beat[] = ["rest", "lift", "read1", "read2", "happy", "back"];
const POSES: Record<Beat, EyePose> = {
  rest: { mood: "look", look: { x: 0, y: 1 } },
  lift: { mood: "look", look: { x: 0, y: .3 } },
  read1: { mood: "look", look: { x: -.45, y: .35 } },
  read2: { mood: "look", look: { x: .45, y: .4 } },
  happy: { mood: "happy" },
  back: { mood: "look", look: { x: 0, y: .9 } },
};
/** The folders in the drawer, all alike, seen straight on: they stand one exactly behind the other, so the stack reads as one. */
const STACK = [0, 1, 2, 3];
const TAB = 26;
const FOLDER = { x: 29, width: 46, height: 38 };
const stackTop = (_n: number) => 100;
/** Held up under the eye: even the tab stays below the middle of the pupil, so at least half of
 *  the eye always shows over the folder (pupil centre 56 + look.y × 20; see AsterEye REACH). */
const LIFTED = 73;
/** How far the cabinet sits below its first drawing (viewBox units), i.e. how much higher Aster stands over it. */
const DROP = 8;

/** A plain folder with its tab: every folder is the same. */
function Folder({ top }: { top: number }) {
  const { x, width, height } = FOLDER;
  const t = x + TAB;
  const d = `M${x} ${top + 2}Q${x} ${top} ${x + 2} ${top}H${t}L${t + 2.5} ${top - 5}H${t + 11.5}L${t + 14} ${top}H${x + width - 2}Q${x + width} ${top} ${x + width} ${top + 2}V${top + height}H${x}Z`;
  return <>
    <path className="scene-gap" d={d} />
    <path className="scene-solid" d={d} />
  </>;
}

export function FolderScene({ reduced }: SceneProps) {
  const phase = useLoop(PHASES, reduced, 2);
  const beat = BEATS[phase];
  useDirect(POSES[beat]);
  const up = beat !== "rest" && beat !== "back";
  useEffect(() => { if (!reduced && (beat === "lift" || beat === "back")) eyeSound.glance(); }, [beat, reduced]);
  const front = stackTop(STACK.length - 1);
  return <svg className="scene-layer is-front" viewBox={BOX} aria-hidden="true">
    {/* The whole cabinet sits a little lower under Aster, so the lifted folder leaves more of the eye in view. */}
    <g transform={`translate(0 ${DROP})`}>
    {/* The stack: the front folder is the one Aster takes. */}
    {STACK.slice(0, -1).map((n) => <Folder key={n} top={stackTop(n)} />)}
    <motion.g initial={false} animate={{ y: up ? LIFTED - front : 0 }}
      transition={reduced ? { duration: 0 } : up
        ? { type: "spring", stiffness: 210, damping: 19 }
        : { duration: .42, ease: [.5, 0, .75, 0] }}>
      <Folder top={front} />
    </motion.g>
    {/* The cabinet: its closed lower drawer; the upper one is pulled out, in front. */}
    <path className="scene-gap" d="M18 128H86V170Q86 175 81 175H23Q18 175 18 170Z" />
    <path className="scene-solid" d="M18 128H86V170Q86 175 81 175H23Q18 175 18 170Z" />
    <rect className="scene-cut-fill" x="42" y="160" width="20" height="5" rx="2.5" />
    {/* The open drawer, in front of the sheets. */}
    <path className="scene-gap" d="M12 114Q12 110 16 110H88Q92 110 92 114V144Q92 150 86 150H18Q12 150 12 144Z" />
    <path className="scene-solid" d="M12 114Q12 110 16 110H88Q92 110 92 114V144Q92 150 86 150H18Q12 150 12 144Z" />
    <rect className="scene-cut-fill" x="41" y="126" width="22" height="5" rx="2.5" />
    </g>
  </svg>;
}
