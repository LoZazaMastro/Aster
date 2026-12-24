import { useEffect, useState } from "react";
import { api } from "../api";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { gameById, toast, useStore } from "../store";
import type { Game, InstallProgress } from "../types";
import { ActionConfirmation } from "./ActionConfirmation";

function candidate(game: Game | null | undefined, transfer: InstallProgress | undefined) {
  if (!game || game.source !== "steam" || game.installed || transfer?.id !== game.id ||
      transfer.update || transfer.percent >= 100) return;
  if (transfer.state === "pending" && (transfer.queuePosition ?? 0) > 0) return game.id;
  if (!transfer.steamControls || transfer.steamCancelable === false) return;
  if (transfer.state === "paused" || (transfer.state === "downloading" && transfer.downloaded < transfer.total)) {
    return game.id;
  }
}

// Both the activity panel and the game page can be mounted for the same transfer.
const sending = new Set<string>();
async function discard(id: string, queued: boolean, withdrawal?: string) {
  if (queued !== !!withdrawal) return;
  const transfer = useStore.getState().installs[id];
  if (sending.has(id) || candidate(gameById(id), transfer) !== id || queued !== (transfer.state === "pending")) return;
  sending.add(id);
  try {
    // Only the native canceled event may remove a row or announce success.
    await api.cancelSteamInstall(id, queued, withdrawal);
  } catch (error) {
    toast(errorText(error), "warn", "installs", id);
  } finally {
    sending.delete(id);
  }
}

/** Steam also reports other apps' downloads. Recheck ownership when a live transfer becomes eligible again. */
export function useSteamInstallCancel(game: Game | null | undefined, transfer: InstallProgress | undefined) {
  const id = candidate(game, transfer);
  const phase = id && transfer?.state;
  const queued = phase === "pending";
  const ready = !queued && transfer?.steamCancelable === true;
  const started = !!id && !!transfer?.downloaded;
  type Approval = { id: string; phase: typeof phase; withdrawal?: string };
  const [allowed, setAllowed] = useState<Approval>();
  const [asking, setAsking] = useState<Approval>();
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let current = true;
    setAllowed(undefined);
    setAsking(undefined);
    if (id) {
      const check = queued ? api.steamInstallWithdrawal(id) : api.steamInstallCancelable(id);
      void check.then(result => {
        if (!current || !result || queued !== (typeof result === "string")) return;
        setAllowed({ id, phase, withdrawal: typeof result === "string" ? result : undefined });
      }).catch(() => { /* An unavailable client cannot confirm ownership. */ });
    }
    return () => { current = false; };
  }, [id, phase, queued, started, ready, attempt]);
  const ask = id && allowed?.id === id && allowed.phase === phase
    ? () => { if (!sending.has(id)) setAsking(allowed); } : undefined;
  const close = () => setAsking(undefined);
  const dialog = ask && id && asking && asking === allowed && game ?
    <ActionConfirmation key={id} title={t("Cancel download?")}
      description={queued ? t("{name} will be removed from the download queue.", { name: game.name })
        : t("Steam will delete the partial download for {name}.", { name: game.name })}
      confirmLabel={t("Cancel download")} cancelLabel={t("No")} showCancel danger icon="trash"
      priority={Layer.modal + 1} close={close} confirm={() => {
        close();
        void discard(id, queued, asking.withdrawal).finally(() => {
          // A replacement may have the same title, phase and byte count.
          if (queued) setAttempt(previous => previous + 1);
        });
      }} /> : null;
  return { ask, dialog };
}
