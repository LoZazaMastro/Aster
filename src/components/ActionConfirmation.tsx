import { useSurfaceDialog } from "../surface";
import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { useRef } from "react";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { AccountCard, type AccountAction } from "./AccountCard";
import { HintBar, useHints } from "./Hints";
import "./action-confirmation.css";

export function ActionConfirmation({ title, description, confirmLabel, cancelLabel, icon = "check", close, confirm, priority, showCancel = false, danger = false, initialAction }: {
  title: string; description: string; confirmLabel: string; icon?: "check" | "trash";
  close: () => void; confirm: () => void; priority: number; showCancel?: boolean; cancelLabel?: string; danger?: boolean;
  /** Where the focus starts when both actions are shown. Cancel unless the question is a harmless offer. */
  initialAction?: "confirm" | "cancel";
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const settled = useRef(false);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  useSurfaceDialog(dialog, ".keyflow-step.is-focused");
  const finish = (action: () => void) => {
    if (!present || settled.current) return;
    settled.current = true;
    action();
  };
  const actions: AccountAction[] = [{ id: "confirm", icon, label: confirmLabel, run: () => finish(confirm), danger }];
  if (showCancel) actions.push({ id: "cancel", icon: danger ? "back" : "cancel", label: cancelLabel ?? t("Cancel"), run: () => finish(close) });
  useInput((action, repeat) => {
    if (!present || settled.current) return "silent";
    if (!repeat && action === "b") finish(close);
    else if (!repeat && action === "a") {
      if (showCancel) return false;
      finish(confirm);
    } else if (showCancel && (action === "up" || action === "down")) return false;
    return "silent";
  }, priority);
  useHints([["a", showCancel ? "Select" : "Confirm"], ["b", "Cancel"]], priority);

  return <dialog ref={dialog} className={`action-confirm${danger ? " is-danger-confirmation" : ""}`} aria-label={title}
    onCancel={(event) => { event.preventDefault(); finish(close); }}>
    <motion.div className="action-confirm-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <AccountCard role="alertdialog" active={present} title={title} inputPriority={danger ? priority - .5 : undefined}
        intro={description} onClose={() => finish(close)} backLabel="Cancel"
        actions={actions} initialAction={showCancel ? initialAction ?? "cancel" : undefined} />
      <HintBar />
    </motion.div>
  </dialog>;
}

export function AppRemovalConfirmation({ name, close, confirm }: { name: string; close: () => void; confirm: () => void }) {
  return <ActionConfirmation title={t("Remove {name} from Aster?", { name })}
    description={t("Only the shortcut in Aster will be removed.")}
    confirmLabel={t("Remove")} icon="trash" priority={Layer.modal + 1} showCancel close={close} confirm={confirm} />;
}
