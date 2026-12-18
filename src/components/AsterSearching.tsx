import { motion, useReducedMotion } from "motion/react";
import { useEffect, useId, useState, type CSSProperties, type ReactNode } from "react";
import { COUNTER_PATH, MONOGRAM_BOX, MONOGRAM_PATH, PUPIL } from "../brandMark";
import { t } from "../i18n";
import "./aster-searching.css";

/**
 * Aster searching: a magnifying glass held in front of the eye, the pupil big behind the lens,
 * scanning slowly from spot to spot. Shown only for searches that take a while: it fades in after
 * `delay` ms (200 by default), so instant results never flash it, and always fades in and out.
 */
const SPOTS = [{ x: -11, y: -6 }, { x: 10, y: -9 }, { x: 12, y: 8 }, { x: -9, y: 9 }, { x: 0, y: -2 }];

export function AsterSearching({ caption, size, delay = 200, className = "" }: {
  caption?: ReactNode;
  size?: string;
  delay?: number;
  className?: string;
}) {
  const reduced = useReducedMotion();
  const clip = "aster-search-" + useId().replace(/:/g, "");
  const [shown, setShown] = useState(delay <= 0);
  const [spot, setSpot] = useState(0);
  useEffect(() => {
    if (delay <= 0) return;
    const timer = window.setTimeout(() => setShown(true), delay);
    return () => window.clearTimeout(timer);
  }, [delay]);
  useEffect(() => {
    if (!shown || reduced) return;
    let timer = 0;
    const next = () => {
      setSpot((value) => (value + 1 + Math.floor(Math.random() * (SPOTS.length - 1))) % SPOTS.length);
      timer = window.setTimeout(next, 900 + Math.random() * 900);
    };
    timer = window.setTimeout(next, 700);
    return () => window.clearTimeout(timer);
  }, [shown, reduced]);
  if (!shown) return null;
  const { x, y } = reduced ? { x: 0, y: 0 } : SPOTS[spot];
  const move = { type: "spring" as const, stiffness: 140, damping: 18 };
  const style = size ? { "--aster-search-size": size } as CSSProperties : undefined;
  return <motion.span className={`aster-searching ${className}`.trim()} role="status" aria-label={typeof caption === "string" ? caption : t("Searching…")}
    style={style} initial={{ opacity: 0, scale: .9 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0, scale: .96 }} transition={{ duration: .22 }}>
    <svg viewBox={`-6 -6 ${MONOGRAM_BOX.width + 34} ${MONOGRAM_BOX.height + 30}`} aria-hidden="true">
      <defs><clipPath id={clip}><path d={COUNTER_PATH} /></clipPath>
        <clipPath id={clip + "-lens"}><circle cx={PUPIL.cx} cy={PUPIL.cy} r={23} /></clipPath></defs>
      <path className="aster-searching-ink" d={MONOGRAM_PATH} />
      {/* The pupil behind the glass looks bigger: drawn twice, small outside the lens and magnified inside it. */}
      <motion.g clipPath={`url(#${clip})`} initial={false} animate={{ x, y }} transition={move}>
        <circle className="aster-searching-dot" cx={PUPIL.cx} cy={PUPIL.cy} r={PUPIL.r} />
      </motion.g>
      <motion.g initial={false} animate={{ x: x * 1.15, y: y * 1.15, rotate: x * .6 }} transition={{ ...move, stiffness: 110 }}
        style={{ transformOrigin: `${PUPIL.cx}px ${PUPIL.cy}px` }}>
        <g clipPath={`url(#${clip}-lens)`}>
          <circle className="aster-searching-glass" cx={PUPIL.cx} cy={PUPIL.cy} r={23} />
          <circle className="aster-searching-dot" cx={PUPIL.cx} cy={PUPIL.cy} r={PUPIL.r * 1.32} />
          <path className="aster-searching-glint" d={`M${PUPIL.cx - 15} ${PUPIL.cy - 6}a16 16 0 0 1 10 -11`} />
        </g>
        {/* A thin cut in the page colour keeps the glass readable where it crosses the letter. */}
        <circle className="aster-searching-cut" cx={PUPIL.cx} cy={PUPIL.cy} r={23} />
        <path className="aster-searching-cut is-handle" d={`M${PUPIL.cx + 16.5} ${PUPIL.cy + 16.5}L${PUPIL.cx + 36} ${PUPIL.cy + 36}`} />
        <circle className="aster-searching-rim" cx={PUPIL.cx} cy={PUPIL.cy} r={23} />
        <path className="aster-searching-handle" d={`M${PUPIL.cx + 16.5} ${PUPIL.cy + 16.5}L${PUPIL.cx + 36} ${PUPIL.cy + 36}`} />
      </motion.g>
    </svg>
    {caption && <span className="aster-searching-caption">{caption}</span>}
  </motion.span>;
}
