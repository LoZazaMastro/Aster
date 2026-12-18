import type { CSSProperties } from "react";

/** Determinate progress: an ink line with the point of light at its head. For waits with no
 *  measure use the Aster loading animation, not this bar. */
export function Progress({ value, label, className = "" }: { value: number; label: string; className?: string }) {
  const percent = Math.max(0, Math.min(100, Number.isFinite(value) ? value : 0));
  return <div role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(percent)}
    className={`ui-progress${className ? " " + className : ""}`} style={{ "--ui-progress": `${percent}%` } as CSSProperties} />;
}
