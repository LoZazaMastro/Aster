import { useEffect, useId, useState } from "react";
import { animate, motion, useMotionValue } from "motion/react";
import { COUNTER_PATH, MONOGRAM_BOX, MONOGRAM_PATH, PUPIL } from "../brandMark";
import { useMascotReducedMotion } from "./AsterEye";
import { useLoop } from "./asterScenes/director";
import "./asterScenes/scenes.css";
import "./emulation-intro.css";

const ease = [.2, .72, .28, 1] as const;
const discRadius = 27;
const discDepth = .46;
const spacing = 6.5;
const pile = { x: 169, y: 94 };
const bottomDiscY = pile.y + 3 * spacing;
const mascot = { x: 40, y: 25, scale: .8 };
const eye = { x: mascot.x + PUPIL.cx * mascot.scale, y: mascot.y + PUPIL.cy * mascot.scale };
const scan = { x: eye.x, y: 114 };
const mark = `translate(${mascot.x} ${mascot.y}) scale(${mascot.scale})`;

const eyeTurns = 15;
const referenceTurnSeconds = 1.05;
const speedIncrease = 9;
// v = v0 × (1 + 9 sin²(πt)), so its mean is 5.5 × v0.
const scanDuration = eyeTurns * referenceTurnSeconds / (1 + speedIncrease / 2);
const scanDelay = .09;
const timing = [720, 560, Math.ceil((scanDuration + scanDelay) * 1000) + 70, 680, 360] as const;
const reflectionTurns = Math.round(scanDuration / referenceTurnSeconds);
const reflectionAngles = Array.from({ length: 16 * reflectionTurns + 1 }, (_, point) => {
  const phase = point * Math.PI / 8;
  return (phase - .4 * reflectionTurns * Math.sin(phase / reflectionTurns)) * 180 / Math.PI;
});

function gazeAtDisc(rimX: number, rimDepth: number) {
  // The target lies on the floor plane below the mascot. The far and near edges also
  // have different sight distances, so the apparent ellipse is not pasted into the eye.
  const x = scan.x + rimX - eye.x;
  const y = scan.y + rimDepth * discDepth - eye.y;
  const forward = 80 + rimDepth * .35;
  const scale = 35 / Math.hypot(x, y, forward);
  return { x: x * scale, y: y * scale };
}

const firstGaze = gazeAtDisc(discRadius, 0);
const lowerGaze = gazeAtDisc(0, 0);

function Disc({ turning }: { turning?: boolean }) {
  return <g transform={`scale(1 ${discDepth})`}>
    <circle r={discRadius} className="scene-gap" />
    <circle r={discRadius} className="scene-solid" />
    <circle r="6.8" className="scene-cut-fill" />
    {turning !== undefined && <motion.circle data-disc-reflections r="19" pathLength="100" strokeDasharray="8 42"
      className="scene-cut" style={{ transformBox: "fill-box", transformOrigin: "center", strokeWidth: 1.6 }}
      initial={false}
      animate={turning ? { rotate: reflectionAngles, opacity: [0, .52, .52, 0] } : { rotate: 0, opacity: 0 }}
      transition={turning ? {
        rotate: { duration: scanDuration, delay: scanDelay, ease: "linear" },
        opacity: { duration: scanDuration, delay: scanDelay, times: [0, .18, .8, 1] },
      } : { duration: 0 }} />}
  </g>;
}

const tubeGlyph = [
  "...#####.#",
  "..########",
  ".###...###",
  "###.....##",
  "##......##",
  "##......##",
  "###.....##",
  ".###...###",
  "..########",
  "...#####.#",
];
const tubeColumns = 16;
const tubeGazes = {
  center: [6, 7],
  right: [6, 8],
  upper: [5, 7],
  left: [6, 6],
} as const;
type TubeGaze = keyof typeof tubeGazes;
const tubeLookAround: ReadonlyArray<readonly [TubeGaze, number]> = [
  ["center", 4500], ["right", 680], ["center", 3700],
  ["upper", 530], ["left", 730], ["center", 5900],
];
const tubePixels = Array.from({ length: 14 * tubeColumns }, (_, cell) => {
  const row = Math.floor(cell / tubeColumns);
  const column = cell % tubeColumns;
  const eye = Object.entries(tubeGazes)
    .filter(([, [top, start]]) => row >= top && row <= top + 1 && column >= start && column <= start + 1)
    .map(([gaze]) => gaze).join(" ");
  const lid = row === 7 && column >= 5 && column <= 9;
  return { row, column, eye, lid, lit: tubeGlyph[row - 2]?.[column - 3] === "#" };
});

export function EmulationCrtArt() {
  const reduced = useMascotReducedMotion();
  const [gaze, setGaze] = useState<TubeGaze>("center");
  useEffect(() => {
    if (reduced) return;
    let frame = 0;
    let timer: ReturnType<typeof setTimeout>;
    const show = () => {
      const [next, hold] = tubeLookAround[frame];
      setGaze(next);
      frame = (frame + 1) % tubeLookAround.length;
      timer = setTimeout(show, hold);
    };
    show();
    return () => clearTimeout(timer);
  }, [reduced]);
  return <div className="setup-emulation-crt" data-emulation-illustration="crt" aria-hidden="true">
    <div className="setup-emulation-crt-screen">
      <div className="setup-emulation-crt-mark" data-crt-grid data-crt-gaze={reduced ? "center" : gaze} data-crt-blink={!reduced || undefined}>
        {tubePixels.map(({ row, column, lit, eye, lid }, index) => <span key={index} data-crt-pixel={lit ? "on" : "off"}
          data-crt-eye={eye || undefined} data-crt-lid={lid || undefined}
          style={{ gridRowStart: row + 1, gridColumnStart: column + 1 }} />)}
      </div>
    </div>
    <div className="setup-emulation-crt-controls"><span /><i /></div>
  </div>;
}

/* The Enhancements step: Aster, drawn in pixels exactly as on the emulation intro's tube screen,
   turns sharp as if by magic, and a few small stars mark the moment. Nothing else around it. */
// The pixel mascot is the tube's own drawing (tubeGlyph), its pupil where the tube's centre gaze lights.
const magicCell = 10;
const magicGrid = { x: 16, y: 16 };
// Pixels keep the tube's gap between them (about 15 % of a cell).
const magicDot = magicCell * .85;
const magicPupil = { row: tubeGazes.center[0] - 2, column: tubeGazes.center[1] - 3 };
// The transformation is a wave of light crossing the mascot diagonally, from the top left.
// Its soft front sits where x + y = 2t; t runs from waveStart to waveEnd during the wave.
const waveStart = 4;
const waveEnd = 128;
const waveSeconds = 1.25;
/** When the wave's front reaches a point, in seconds from the start of the wave. */
function waveAt(x: number, y: number) {
  return Math.min(1, Math.max(0, ((x + y) / 2 - waveStart) / (waveEnd - waveStart))) * waveSeconds;
}
const magicPixels = tubeGlyph.flatMap((line, row) => [...line].flatMap((cell, column) => {
  const eye = row - magicPupil.row >= 0 && row - magicPupil.row <= 1 && column - magicPupil.column >= 0 && column - magicPupil.column <= 1;
  if (cell !== "#" && !eye) return [];
  const x = magicGrid.x + column * magicCell + (magicCell - magicDot) / 2;
  const y = magicGrid.y + row * magicCell + (magicCell - magicDot) / 2;
  return [{ x, y, eye, at: waveAt(x + magicDot / 2, y + magicDot / 2) }];
}));
// The sharp mascot fills the same square the pixels cover.
const magicArea = tubeGlyph.length * magicCell;
const magicScale = magicArea / MONOGRAM_BOX.height;
const magicOrigin = { x: magicGrid.x + (magicArea - MONOGRAM_BOX.width * magicScale) / 2, y: magicGrid.y };
const magicMark = `translate(${magicOrigin.x} ${magicOrigin.y}) scale(${magicScale})`;
// Beats: blocky, the wave, sharp with the stars, back to blocky.
const magicTiming = [1500, Math.round(waveSeconds * 1000) + 250, 2000, 900] as const;
// The stars burst out as the wave ends, the nearest to its path first.
const magicStars = [
  { x: 10, y: 22, size: 5, delay: .1 }, { x: 120, y: 14, size: 6.5, delay: 0 }, { x: 124, y: 96, size: 4.5, delay: .22 },
  { x: 12, y: 108, size: 6, delay: .06 }, { x: 66, y: 6, size: 4, delay: .28 }, { x: 100, y: 126, size: 5, delay: .16 },
  { x: 36, y: 62, size: 3.2, delay: .34 }, { x: 98, y: 50, size: 3.6, delay: .4 },
] as const;

function Sparkle({ size }: { size: number }) {
  const s = size;
  const w = size * .28;
  return <path d={`M0 ${-s}Q${w} ${-w} ${s} 0Q${w} ${w} 0 ${s}Q${-w} ${w} ${-s} 0Q${-w} ${-w} 0 ${-s}Z`} className="scene-light" />;
}

export function EmulationMagicArt() {
  const reduced = useMascotReducedMotion();
  const beat = useLoop(magicTiming, reduced, 2);
  const ids = useId();
  const reveal = ids + "-reveal";
  const front = ids + "-front";
  const glint = ids + "-glint";
  const shape = ids + "-shape";
  const waving = beat === 1 && !reduced;
  const sharp = reduced || beat === 1 || beat === 2;
  const sparkling = beat === 2 && !reduced;
  const returning = beat === 3 && !reduced;
  // The wave's front, as a diagonal translation of a gradient square centred on it.
  const wave = reduced || beat === 2 ? { x: waveEnd + 40, y: waveEnd + 40 } : waving ? { x: [waveStart - 40, waveEnd + 40], y: [waveStart - 40, waveEnd + 40] } : { x: waveStart - 40, y: waveStart - 40 };
  const waveTransition = waving ? { duration: waveSeconds + .3, ease: "linear" as const } : { duration: 0 };

  return <div className="setup-emulation-scene is-magic" data-emulation-illustration="magic" data-scene-beat={beat} aria-hidden="true">
    <svg className="scene-layer" viewBox="0 0 132 132" focusable="false">
      <defs>
        {/* White behind the front (top left), black ahead of it, with a soft edge between. */}
        <linearGradient id={front} x1="0" y1="0" x2="1" y2="1">
          <stop offset=".44" stopColor="#fff" /><stop offset=".56" stopColor="#000" />
        </linearGradient>
        <linearGradient id={glint} x1="0" y1="0" x2="1" y2="1">
          <stop offset=".42" style={{ stopColor: "var(--accent, #ffcf12)", stopOpacity: 0 }} />
          <stop offset=".5" style={{ stopColor: "var(--accent, #ffcf12)", stopOpacity: .9 }} />
          <stop offset=".58" style={{ stopColor: "var(--accent, #ffcf12)", stopOpacity: 0 }} />
        </linearGradient>
        <mask id={reveal} maskUnits="userSpaceOnUse" x="0" y="0" width="132" height="132">
          <motion.g initial={false} animate={wave} transition={waveTransition}>
            <rect x="-200" y="-200" width="400" height="400" fill={`url(#${front})`} />
          </motion.g>
        </mask>
        <clipPath id={shape}><path d={MONOGRAM_PATH} transform={magicMark} /></clipPath>
      </defs>
      {/* Where the wave passes, each pixel turns and shrinks into nothing, like a spark going out. */}
      <g data-magic-blocky>
        {magicPixels.map(({ x, y, eye, at }) => <motion.rect key={`${x}-${y}`} x={x} y={y} width={magicDot} height={magicDot}
          className={eye ? "scene-light" : "scene-solid"} style={{ transformBox: "fill-box", transformOrigin: "center" }}
          initial={false}
          animate={sharp ? { opacity: 0, scale: 0, rotate: 90 } : { opacity: 1, scale: 1, rotate: 0 }}
          transition={reduced ? { duration: 0 } : waving ? { duration: .42, delay: at, ease }
            : returning ? { duration: .32, delay: (waveSeconds - at) * .36, ease } : { duration: 0 }} />)}
      </g>
      {/* Behind the front the sharp mascot appears, and a band of light runs over it. */}
      <motion.g data-magic-sharp initial={false} animate={{ opacity: returning ? 0 : 1 }}
        transition={returning ? { duration: .5, ease } : { duration: 0 }}>
        <g mask={`url(#${reveal})`}>
          <path d={MONOGRAM_PATH} transform={magicMark} className="scene-solid" />
          <circle cx={magicOrigin.x + PUPIL.cx * magicScale} cy={magicOrigin.y + PUPIL.cy * magicScale} r={PUPIL.r * magicScale}
            className="scene-light" />
        </g>
        <g clipPath={`url(#${shape})`}>
          <motion.g initial={false} animate={wave} transition={waveTransition}>
            <motion.rect x="-200" y="-200" width="400" height="400" fill={`url(#${glint})`}
              initial={false} animate={{ opacity: waving ? 1 : 0 }} transition={{ duration: waving ? .2 : .3 }} />
          </motion.g>
        </g>
      </motion.g>
      {magicStars.map(({ x, y, size, delay }) => <g key={`${x}-${y}`} transform={`translate(${x} ${y})`}>
        <motion.g initial={false} style={{ transformBox: "fill-box", transformOrigin: "center" }}
          animate={sparkling && !reduced ? { opacity: [0, 1, 1, 0], scale: [.2, 1.1, .9, .3], rotate: [0, 25, 45, 60] } : { opacity: 0, scale: .2, rotate: 0 }}
          transition={sparkling && !reduced ? { duration: 1.3, delay, times: [0, .3, .7, 1], ease } : { duration: 0 }}>
          <Sparkle size={size} />
        </motion.g>
      </g>)}
    </svg>
  </div>;
}

export function EmulationIntroArt({ still = false }: { still?: boolean }) {
  const prefersReduced = useMascotReducedMotion();
  const reduced = prefersReduced || still;
  const beat = useLoop(timing, reduced, 2);
  const socket = useId();
  const pickingUp = beat === 1;
  const scanning = beat === 2;
  const passing = beat === 3;
  const resetting = beat === 4;
  const pileLowered = beat !== 0;
  const discPosition = placing();
  const pupilX = useMotionValue(reduced ? 0 : 13);
  const pupilY = useMotionValue(lowerGaze.y);

  useEffect(() => {
    if (reduced) {
      pupilX.set(0);
      pupilY.set(lowerGaze.y);
      return;
    }
    if (scanning) {
      const reading = animate(0, 1, {
        duration: scanDuration, delay: scanDelay, ease: "linear",
        onUpdate(fraction) {
          const cycle = fraction * 2 * Math.PI;
          const turns = eyeTurns * fraction -
            (speedIncrease * scanDuration / (4 * Math.PI * referenceTurnSeconds)) * Math.sin(cycle);
          const angle = turns * 2 * Math.PI;
          const gaze = gazeAtDisc(discRadius * Math.cos(angle), discRadius * Math.sin(angle));
          pupilX.set(gaze.x);
          pupilY.set(gaze.y);
        },
      });
      return () => reading.stop();
    }

    const pose = pickingUp ? firstGaze : { x: beat > 2 ? -11 : 13, y: lowerGaze.y };
    const transition = { duration: pickingUp ? .56 : .3, ease };
    const horizontal = animate(pupilX, pose.x, transition);
    const vertical = animate(pupilY, pose.y, transition);
    return () => { horizontal.stop(); vertical.stop(); };
  }, [beat, pickingUp, pupilX, pupilY, reduced, scanning]);

  function placing() {
    if (reduced) return { x: scan.x, y: scan.y, opacity: 1 };
    if (pickingUp) return { x: [pile.x, 137, scan.x], y: [bottomDiscY, bottomDiscY + 1, scan.y], opacity: 1 };
    if (scanning) return { x: scan.x, y: scan.y, opacity: 1 };
    if (passing) return { x: 31, y: scan.y, opacity: 0 };
    return { x: pile.x, y: bottomDiscY, opacity: resetting ? 0 : 1 };
  }

  return <div className="setup-emulation-scene" data-emulation-illustration="compact-discs" data-scene-beat={beat} aria-hidden="true">
    <svg className="scene-layer" viewBox="0 0 220 132" focusable="false">
      <defs><clipPath id={socket}><path d={COUNTER_PATH} transform={mark} /></clipPath></defs>
      <path d={MONOGRAM_PATH} transform={mark} className="scene-solid" />
      <g clipPath={`url(#${socket})`}>
        <g transform={`translate(${eye.x} ${eye.y})`}>
          <motion.circle data-disc-scan-eye r={PUPIL.r * mascot.scale} className="scene-light"
            style={{ x: pupilX, y: pupilY }} />
        </g>
      </g>
      <motion.g data-disc-moving initial={false} animate={discPosition}
        transition={reduced ? { duration: 0 } : pickingUp
          ? { duration: .56, times: [0, .4, 1], ease }
          : passing ? { x: { duration: .65, ease }, opacity: { duration: .38, delay: .26 } }
          : { duration: 0 }}>
        <Disc turning={scanning && !reduced} />
      </motion.g>
      <g transform={`translate(${pile.x} ${pile.y})`}>
        <motion.g data-disc-pile initial={false} animate={{ y: pileLowered ? spacing : 0 }}
          transition={pickingUp ? { duration: .35, delay: .16, ease } : { duration: 0 }}>
          {[2, 1, 0].map(layer => <g key={layer} transform={`translate(0 ${layer * spacing})`}><Disc /></g>)}
          <motion.g data-disc-refill transform={`translate(0 ${-spacing})`} initial={false}
            animate={{ opacity: pileLowered ? 1 : 0 }}
            transition={pickingUp ? { duration: .34, delay: .18 } : { duration: 0 }}>
            <Disc />
          </motion.g>
        </motion.g>
      </g>
    </svg>
  </div>;
}
