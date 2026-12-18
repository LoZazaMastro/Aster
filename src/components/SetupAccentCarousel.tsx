import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { useEffect, useRef, type CSSProperties } from "react";
import { PUPIL } from "../brandMark";
import { HAPPY_OFFSET_Y, PUPIL_SPRING } from "./AsterEye";
import { t } from "../i18n";

/**
 * The accent colours as a carousel through Aster's eye: half of them in a row on its left, half
 * on its right, and the chosen one inside the «a» as its pupil. Left and right turn the row: the
 * next colour shrinks and slides into the eye, settling with a small bounce, and the one that was
 * there comes out and takes its place in the row. The row wraps, so the halves stay even.
 *
 * Drawn in screen space, centred on the pupil; the host (setup) knows where the eye stands.
 */
export type CarouselColor = { id: string; label: string; color: string; automatic?: boolean };

const HALF = 4;

export function SetupAccentCarousel({ colors, selected, center, pupil, eyeHalf, reduced, onPick, onConfirm, onLanded, smiling, ownsPupil }: {
  colors: CarouselColor[];
  selected: number;
  smiling: boolean;
  ownsPupil: boolean;
  /** The pupil's centre and radius, px. */
  center: { x: number; y: number };
  pupil: number;
  /** From the pupil to the eye's outer edge, px: the row starts past it. */
  eyeHalf: number;
  reduced: boolean;
  onPick: (index: number) => void;
  onConfirm: () => void;
  /** The colour is in place: the eye takes it. */
  onLanded: (index: number) => void;
}) {
  const n = colors.length;
  const present = useIsPresent();
  const pick = useRef(onPick);
  pick.current = onPick;
  const active = useRef(selected);
  active.current = selected;
  useEffect(() => {
    if (!present || n < 2) return;
    let distance = 0, last = -Infinity;
    const turn = (event: WheelEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey) return;
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
      if (!delta) return;
      event.preventDefault();
      if (event.timeStamp - last > 160 || Math.sign(distance) !== Math.sign(delta)) distance = 0;
      last = event.timeStamp;
      distance += delta;
      // Wheel detents pass at once. Accumulate high-resolution trackpad deltas.
      if (event.deltaMode === WheelEvent.DOM_DELTA_PIXEL && Math.abs(distance) < 38) return;
      active.current = (active.current + Math.sign(distance) + n) % n;
      distance = 0;
      pick.current(active.current);
    };
    window.addEventListener("wheel", turn, { passive: false });
    return () => window.removeEventListener("wheel", turn);
  }, [present, n]);
  const rem = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
  const radius = Math.max(12, 1.35 * rem);
  const spacing = Math.max(36, 4.2 * rem);
  const first = eyeHalf + Math.max(26, 2.6 * rem) + radius;
  // Which side each colour was on: a colour that wraps round from one end to the other fades
  // out and back in instead of crossing the eye.
  const lanes = useRef(new Map<string, { lane: number; epoch: number }>());
  const slot = (index: number) => ((index - selected + HALF + n * 2) % n) - HALF;
  const landed = useRef(selected);
  useEffect(() => {
    if (landed.current === selected) return;
    landed.current = selected;
    if (reduced) { onLanded(selected); return; }
    const timer = window.setTimeout(() => onLanded(selected), 300);
    return () => window.clearTimeout(timer);
  }, [selected, reduced, onLanded]);

  return <div className="setup-accent-carousel" role="radiogroup" aria-label={t("Accent color")}
    style={{ left: center.x, top: center.y } as CSSProperties}>
    <AnimatePresence initial={false}>
      {colors.map((entry, index) => {
        const r = slot(index);
        const lane = Math.sign(r);
        const memory = lanes.current.get(entry.id) ?? { lane, epoch: 0 };
        if (memory.lane !== 0 && lane !== 0 && memory.lane !== lane) memory.epoch++;
        memory.lane = lane;
        lanes.current.set(entry.id, memory);
        const inEye = r === 0;
        const x = inEye ? 0 : Math.sign(r) * (first + (Math.abs(r) - 1) * spacing);
        const scale = inEye ? pupil / radius : 1;
        const y = inEye && smiling ? HAPPY_OFFSET_Y * pupil / PUPIL.r : 0;
        // A distance from the eye dims the far ends of the row a little.
        const far = Math.abs(r) >= HALF;
        return <motion.button type="button" key={entry.id + ":" + memory.epoch} role="radio" aria-checked={inEye} aria-label={t(entry.label)}
          className={`setup-carousel-swatch${entry.automatic ? " is-automatic" : ""}${inEye ? " is-in-eye" : ""}`}
          style={{ width: radius * 2, height: radius * 2, marginLeft: -radius, marginTop: -radius, "--swatch": entry.color } as CSSProperties}
          initial={{ opacity: 0, x, y, scale: .6 }}
          animate={{ opacity: inEye ? Number(ownsPupil) : far ? .55 : 1, x, y, scale }}
          exit={{ opacity: 0, scale: .6, transition: { duration: reduced ? 0 : .18 } }}
          transition={reduced
            ? { duration: 0 }
            : {
                x: { type: "spring", stiffness: 520, damping: 26, mass: .7 },
                scale: { type: "spring", stiffness: 520, damping: 22, mass: .7 },
                y: PUPIL_SPRING,
                opacity: { duration: far ? .12 : 0 },
              }}
          onClick={() => { if (present) inEye ? onConfirm() : onPick(index); }} />;
      })}
    </AnimatePresence>
  </div>;
}
