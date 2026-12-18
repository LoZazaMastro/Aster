import { motion, useReducedMotion } from "motion/react";
import { useEffect, useState, type CSSProperties } from "react";
import { MONOGRAM_BOX } from "../brandMark";
import { t } from "../i18n";
import { AsterEye, type EyeMood } from "./AsterEye";
import "./aster-listening.css";

/**
 * Aster waiting for music: the «a» wears headphones and keeps time, nodding to a beat with a
 * contented eye, now and then glancing up at the notes that float out of the right ear cup.
 * No orbit, no spinner. It appears only after `delay` ms (200 by default), so fast pages never
 * flash it, and it always fades in and out.
 */
export function AsterListening({ size = "6.5rem", delay = 200, label, className = "" }: {
  size?: string;
  delay?: number;
  label?: string;
  className?: string;
}) {
  const reduced = useReducedMotion();
  const [shown, setShown] = useState(delay <= 0);
  const [glance, setGlance] = useState(false);
  useEffect(() => {
    if (delay <= 0) return;
    const timer = window.setTimeout(() => setShown(true), delay);
    return () => window.clearTimeout(timer);
  }, [delay]);
  // Mostly enjoying the beat; every few bars a look up at the notes, then back.
  useEffect(() => {
    if (!shown || reduced) return;
    let timer = 0;
    const loop = (looking: boolean) => {
      setGlance(looking);
      timer = window.setTimeout(() => loop(!looking), looking ? 900 : 2200 + Math.random() * 1400);
    };
    timer = window.setTimeout(() => loop(true), 1600);
    return () => window.clearTimeout(timer);
  }, [shown, reduced]);
  if (!shown) return null;
  const mood: EyeMood = reduced ? "idle" : glance ? "look" : "happy";
  const style = { "--aster-listening-size": size } as CSSProperties;
  const { width, height } = MONOGRAM_BOX;
  return <motion.div className={`aster-listening ${className}`.trim()} role="status" aria-label={label ?? t("Loading…")} style={style}
    initial={{ opacity: 0, scale: .94 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0, scale: .97 }} transition={{ duration: .24, ease: "easeOut" }}>
    <div className="aster-listening-figure" aria-hidden="true">
      <div className="aster-listening-head">
        <AsterEye mood={mood} look={{ x: .55, y: -.7 }} size="var(--aster-listening-size)" />
        {/* Headphones over the mark: a band over the top and a cup on each side. */}
        <svg className="aster-listening-phones" viewBox={`-20 -22 ${width + 40} ${height + 30}`}>
          <path className="aster-listening-band" d={`M-8 62C-8 -6 ${width + 8} -6 ${width + 8} 62`} />
          <rect className="aster-listening-cup" x={-17} y={46} width={17} height={36} rx={7} />
          <rect className="aster-listening-cup" x={width} y={46} width={17} height={36} rx={7} />
          <rect className="aster-listening-cushion" x={-3} y={50} width={5} height={28} rx={2.5} />
          <rect className="aster-listening-cushion" x={width - 2} y={50} width={5} height={28} rx={2.5} />
        </svg>
      </div>
      {!reduced && <svg className="aster-listening-notes" viewBox="0 0 40 60">
        <path className="aster-listening-note" d="M14 40V12l14-4v26a5 4 0 1 1-3-3.7V14l-8 2.3V40a5 4 0 1 1-3-3.7Z" />
        <path className="aster-listening-note is-second" d="M18 44V20a1 1 0 0 1 1-1c4 1 7 4 7 8a4 4 0 0 0-5-3V44a5 4 0 1 1-3-3.7Z" />
      </svg>}
    </div>
  </motion.div>;
}
