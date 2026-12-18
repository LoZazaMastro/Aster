import "./batch-dialog.css";

export function AsterProgress({ label, value, total }: { label: string; value?: number; total?: number }) {
  const maximum = (total ?? 0) > 0 ? total : undefined;
  const current = maximum && value != null ? Math.max(0, Math.min(value, maximum)) : undefined;
  return <div className="batch-dialog-bar" role="progressbar" aria-label={label}
    aria-valuemin={current == null ? undefined : 0} aria-valuemax={current == null ? undefined : maximum}
    aria-valuenow={current}>
    <span style={maximum && current != null ? { width: (100 * current / maximum) + "%" } : undefined} />
  </div>;
}
