import { useSurfaceDialog } from "../surface";
import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { useRef } from "react";
import { t } from "../i18n";
import { Layer } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { AccountCard, type AccountAction } from "./AccountCard";
import { HintBar } from "./Hints";
import "./action-confirmation.css";

/** Andrea, 22 Dec: the way a Steam game starts, when it has more than one, is also chosen from its Properties.
 *  The ways are the ones Steam offered the last time it asked; «Ask every time» brings its question back. */
export function SteamWayChooser({ name, ways, always, choose, close }: {
  name: string; ways: readonly string[]; always?: string; choose: (way: string | undefined) => void; close: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  useSurfaceDialog(dialog, ".keyflow-step.is-focused");
  const kept = always !== undefined && ways.includes(always) ? always : undefined;
  const actions: AccountAction[] = [
    { id: "ask", icon: kept === undefined ? "circleCheck" : "circle", label: t("Ask every time"), scroll: true, run: () => choose(undefined) },
    ...ways.map((way, index): AccountAction => ({
      id: `way-${index}`, icon: way === kept ? "circleCheck" : "circle", label: way, scroll: true, run: () => choose(way),
    })),
  ];
  return <dialog ref={dialog} className="action-confirm" aria-label={t("Steam launch option")}
    onCancel={(event) => { event.preventDefault(); close(); }}>
    <motion.div className="action-confirm-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <AccountCard role="alertdialog" active={present} service="Steam" title={name} intro={t("Steam launch option")}
        onClose={close} actions={actions} inputPriority={Layer.modal + 1}
        initialAction={kept === undefined ? "ask" : `way-${ways.indexOf(kept)}`} />
      <HintBar />
    </motion.div>
  </dialog>;
}
