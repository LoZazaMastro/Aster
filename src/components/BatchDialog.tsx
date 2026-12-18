import { t } from "../i18n";
import { createPortal } from "react-dom";
import { AccountCard, type AccountAction } from "./AccountCard";
import { AsterProgress } from "./AsterProgress";

// A new file starts at its measured width, never at the full span of the waiting animation.
type Progress = { done: number; total: number; fileId?: string };

export function BatchDialog({ title, status, progress, summary, actions, busy, backLabel, onClose, error, completed }: {
  title: string;
  status: string;
  progress?: Progress | true;
  summary?: string;
  actions: readonly AccountAction[];
  busy?: boolean;
  backLabel?: string;
  onClose: () => void;
  error?: string;
  completed?: boolean;
}) {
  const host = document.querySelector(".app") ?? document.body;
  const determinate = progress && progress !== true && progress.total > 0 ? progress : undefined;
  return createPortal(<AccountCard compact immediate className="batch-dialog-card" title={title} actions={actions} busy={busy} feedback={error}
    onClose={onClose} backLabel={backLabel}>
    {(status || progress || summary || completed) && <div className="batch-dialog-progress" data-pending={!!backLabel}>
      {completed ? <div className="batch-dialog-outcome" role="status">
        <span className="batch-dialog-check" aria-hidden="true">✓</span>
        <strong>{t("Operation completed")}</strong>
        {status && status !== t("Operation completed") && <p>{status}</p>}
      </div> : status && <p role="status">{status}</p>}
      {!completed && progress && <AsterProgress key={determinate?.fileId} label={title} total={determinate?.total} value={determinate?.done} />}
      {(summary || backLabel) && <p className="batch-dialog-summary">{summary}</p>}
    </div>}
  </AccountCard>, host);
}
