import type { CSSProperties } from "react";

/**
 * Where setup is: the step's name and a thin ink line with the point of light at its head, the
 * brand's progress. Replaces the row of step tabs: Aster leads the way, the line only says how far.
 */
export function SetupProgress({ step, count, label, of }: { step: number; count: number; label: string; of: string }) {
  const value = count > 1 ? step / (count - 1) * 100 : 100;
  return <div className="setup-progress" role="group" aria-label={`${label}, ${of}`}>
    <span className="setup-progress-label"><b>{label}</b></span>
    <span className="setup-progress-line" role="progressbar" aria-valuemin={1} aria-valuemax={count} aria-valuenow={step + 1}
      style={{ "--setup-progress": value } as CSSProperties}>
      {Array.from({ length: count }, (_, n) => <i key={n} className={n < step ? "is-done" : n === step ? "is-current" : ""} />)}
    </span>
  </div>;
}
