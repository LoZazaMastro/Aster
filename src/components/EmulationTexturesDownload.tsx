import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ActivityOrigin } from "../activityFlights";
import { cancelBatch, enqueueBatch, hideBatch, isBatchPending, queuedDescription, showBatch, useBatchQueue, type Batch } from "../backgroundBatches";
import { emulationTextureLibrary, forgetTextureBatch, installQueuedTexturePack, rememberTextureBatch, texturePhaseText,
  useTextureJob, type LibraryTexturePack } from "../emulator";
import { errorText, t } from "../i18n";
import { TEXTURE_SERVER_UNREACHABLE } from "../notifications";
import { gameDownloadNotice, toast } from "../store";
import { size, speedText } from "../util";
import type { AccountAction } from "./AccountCard";
import { BatchDialog } from "./BatchDialog";

/**
 * Settings › Emulation › «Download every Texture Pack available for your games». Andrea (9 Dec): Aster finds
 * the packs that match the library and downloads them one after the other (each is large, and archive.org
 * serves one download well). Andrea (10 Dec, E22): it runs as the other bulk operations do, in the same
 * dialog, with «Continue in background» and «Cancel», and its icon flies into the RS menu.
 */
const ID = "texturesDownload" as const;
export const texturesBatchTitle = "Download every Texture Pack available for your games";
type Entry = { id: string; name: string; status: "queued" | "installing" | "installed" | "failed"; reason?: string };

function summary(entries: Entry[]) {
  const installed = entries.filter((entry) => entry.status === "installed").length;
  const failed = entries.filter((entry) => entry.status === "failed").length;
  const result = t(installed === 1 ? "1 applied" : "{n} applied", { n: installed });
  return failed ? result + " · " + (failed === 1 ? t("1 error") : t("{failed} errors", { failed })) : result;
}

export function startTexturesBatch(packs: readonly LibraryTexturePack[], origin?: ActivityOrigin, background = false) {
  if (isBatchPending(useBatchQueue.getState().jobs[ID]?.phase)) return true;
  const pending = rememberTextureBatch(packs);
  if (!pending.length) return false;
  const queue: Entry[] = pending.map(({ id, name }) => ({ id, name, status: "queued" }));
  enqueueBatch<Entry[]>(ID, texturesBatchTitle, queue, async ({ signal, update }) => {
    const entries = queue.map((entry) => ({ ...entry }));
    update({ data: entries, done: 0, total: entries.length });
    for (const [index, entry] of entries.entries()) {
      if (signal.aborted) break;
      entry.status = "installing";
      update({ data: [...entries], download: { title: entry.name, gameId: entry.id } });
      try {
        const result = await installQueuedTexturePack(pending[index], signal);
        if (signal.aborted) break;
        if (result?.state !== "installed") throw new Error(t("Operation cancelled"));
        entry.status = "installed";
      } catch (error) {
        if (signal.aborted) break;
        entry.status = "failed";
        entry.reason = errorText(error);
      }
      update({ data: [...entries], done: index + 1, download: undefined });
    }
    const single = entries.length === 1 && entries[0].status === "installed" ? entries[0] : undefined;
    const connection = t(TEXTURE_SERVER_UNREACHABLE);
    update({ detail: !signal.aborted && entries.some((entry) => entry.reason === connection) ? connection : summary(entries), download: undefined,
      onComplete: single ? () => gameDownloadNotice(single, "Texture Pack installed") : undefined });
    return signal.aborted ? "cancelled" : entries.some((entry) => entry.status === "failed") ? "warning" : "complete";
  }, origin, { background, onCancel: forgetTextureBatch });
  return true;
}

export function EmulationTexturesDownload({ onClose, origin }: { onClose: () => void; origin?: ActivityOrigin }) {
  const job = useBatchQueue((state) => state.jobs[ID]) as Batch<Entry[]> | undefined;
  const gameId = job?.phase === "running" ? job.download?.gameId : undefined;
  const pack = useTextureJob(({ job: active }) => active?.id === gameId ? active : undefined);
  // A download already under way is shown as it is; otherwise Aster first looks for the packs and asks.
  const [asking, setAsking] = useState(() => !job || !isBatchPending(job.phase));
  const pending = isBatchPending(job?.phase);
  // Startup can restore this operation while its confirmation or catalogue request is open.
  useLayoutEffect(() => { if (pending) setAsking(false); }, [pending]);
  const [available, setAvailable] = useState<LibraryTexturePack[]>();
  // Settings hands a new onClose at every render: the catalogue is read once, on opening.
  const close = useRef(onClose);
  close.current = onClose;
  useLayoutEffect(() => { showBatch(ID); return () => hideBatch(ID); }, []);

  useEffect(() => {
    if (!asking || pending) return;
    let live = true;
    emulationTextureLibrary().then((library) => {
      if (!live || isBatchPending(useBatchQueue.getState().jobs[ID]?.phase)) return;
      const packs = library.filter((pack) => pack.state === "available");
      if (packs.length) return setAvailable(packs);
      toast(t(library.length ? "Every pack there is for your games is installed" : "No pack was found for the games in your library"), "info");
      close.current();
    }, (error) => {
      if (!live || isBatchPending(useBatchQueue.getState().jobs[ID]?.phase)) return;
      toast(errorText(error), "warn");
      close.current();
    });
    return () => { live = false; };
  }, [asking, pending]);

  if (asking && !pending) {
    // Andrea, 14 Dec: the pop-up opens at once and says it is looking; before, nothing showed until the list was read.
    if (!available) return <BatchDialog key="ask" title={t(texturesBatchTitle)} status={t("Looking for Texture Packs…")} progress actions={[]} onClose={onClose} />;
    const total = available.reduce((sum, pack) => sum + (pack.size ?? 0), 0);
    return <BatchDialog key="ask" title={t(texturesBatchTitle)}
      status={t("Download size {size}. Installation needs about four times that space. You can keep using Aster.", { size: size(total) })}
      summary={t(available.length === 1 ? "1 game" : "{n} games", { n: available.length })}
      actions={[{ id: "download", icon: "check", label: t("Download"), run: () => {
        if (startTexturesBatch(available, origin)) setAsking(false);
        else { toast(queuedDescription(), "info"); onClose(); }
      } }]}
      onClose={onClose} />;
  }
  if (!job) return null;
  const entries = job.data;
  const hide = () => { hideBatch(ID); onClose(); };
  const actions: AccountAction[] = [];
  if (pending) {
    actions.push({ id: "background", icon: "back", label: t("Continue in background"), run: hide });
    if (job.phase !== "stopping") actions.push({ id: "stop", icon: "cancel", label: t("Cancel"), run: () => cancelBatch(ID) });
  }
  const current = entries.find((entry) => entry.status === "installing");
  // The count belongs to the queue. The bar and rate describe only the current file.
  const file = pack?.phase === "download" && pack.received > 0 ? pack : undefined;
  const progress = file && file.total > 0 ? { fileId: file.id, done: file.received, total: file.total } : undefined;
  const detail = [
    pack && !file ? (pack.phase === "download" ? t("Waiting for data…") : texturePhaseText(pack.phase)) : undefined,
    progress ? `${Math.min(100, Math.floor(100 * progress.done / progress.total))}%` : undefined,
    file?.speed && file.speed > 0 && Number.isFinite(file.speed) ? speedText(file.speed) : undefined,
    entries.length ? summary(entries) : undefined,
  ].filter(Boolean).join(" · ");
  const status = job.phase === "queued" ? queuedDescription()
    : job.phase === "stopping" ? t("Canceling…") : job.phase === "cancelled" ? t("Operation cancelled")
    : current ? current.name
    : job.total > 0 ? t("{done} / {total} processed", { done: Math.floor(job.done), total: job.total }) : t("Searching…");
  return <BatchDialog title={t(job.title)} status={status} actions={actions} completed={job.phase === "complete"}
    progress={pending ? progress ?? true : job.total ? { done: job.done, total: job.total } : undefined}
    summary={detail || undefined}
    error={job.error || entries.find((entry) => entry.status === "failed" && entry.reason)?.reason}
    onClose={hide} backLabel={pending ? "Continue in background" : undefined} />;
}
