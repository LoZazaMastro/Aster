import { useLayoutEffect } from "react";
import { cancelMusicScan, listenMusicScan, musicLibrary, type MusicScanProgress } from "../asterApi";
import { isTauri } from "../api";
import { cancelBatch, enqueueBatch, hideBatch, isBatchPending, queuedDescription, showBatch, useBatchQueue, type Batch } from "../backgroundBatches";
import { errorText, t } from "../i18n";
import type { MusicFolder } from "../types";
import { AccountCard, type AccountAction } from "./AccountCard";
import { MusicScanStatus } from "./MusicScanStatus";
import type { ActivityOrigin } from "../activityFlights";

type MusicBatch = "artistSearch" | "refreshMusic";
type ScanResult = { tracks: number; failed: number; artists: number; found: number; progress?: MusicScanProgress };

export function startMusicLibraryRefresh(id: MusicBatch, folders: MusicFolder[], origin?: ActivityOrigin) {
  const paths = [...new Set(folders.map(({ path }) => path.trim()).filter(Boolean))];
  const title = id === "artistSearch" ? "Download missing artist images" : "Refresh music library";
  enqueueBatch<ScanResult>(id, title, { tracks: 0, failed: 0, artists: 0, found: 0 }, async ({ signal, update }) => {
    let currentId: string | undefined;
    let done: (() => void) | undefined;
    let nativeFinished = true;
    let partial = false;
    let stopPromise: Promise<void> | undefined;
    let stopFailed = false;
    let data: ScanResult = { tracks: 0, failed: 0, artists: 0, found: 0 };
    let position = 0;

    const report = (progress?: MusicScanProgress) => update({
      data: { ...data, progress },
      downloading: progress?.phase === "portraits",
      done: position + (progress?.total && ["portraits", "portraitsWaiting", "ready", "partial"].includes(progress.phase)
        ? Math.min(1, progress.checked / progress.total) : 0),
      total: paths.length,
      detail: progress ? t("Music folder {current} of {total}", { current: position + 1, total: paths.length }) : undefined,
    });
    const unlisten = await listenMusicScan((event) => {
      if (signal.aborted || event.scanId !== currentId || !done) return;
      partial = Boolean(event.partial) || event.phase === "partial";
      if (event.phase === "ready" || event.phase === "partial") {
        data.artists += event.total ?? event.checked;
        data.found += Math.max(0, event.checked - (event.unavailable ?? 0));
        done();
        done = undefined;
      }
      report(event);
    }).catch(() => undefined);

    const stop = () => {
      const request = currentId;
      if (!request) return;
      stopPromise = (async () => {
        try {
          // The native request may still be waiting to register on the main thread.
          while (!await cancelMusicScan(request) && !nativeFinished) {
            await new Promise(resolve => window.setTimeout(resolve, 100));
          }
        } catch (error) {
          stopFailed = true;
          update({ error: errorText(error) });
        } finally {
          done?.();
          done = undefined;
        }
      })();
    };

    try {
      signal.addEventListener("abort", stop, { once: true });
      for (const path of paths) {
        if (signal.aborted) break;
        currentId = crypto.randomUUID();
        partial = false;
        report();
        const portraits = new Promise<void>(resolve => { done = resolve; });
        try {
          nativeFinished = false;
          const tracks = await musicLibrary(path, true, currentId, true, id !== "artistSearch", id === "artistSearch").finally(() => { nativeFinished = true; });
          if (signal.aborted) break;
          data.tracks += tracks.length;
          if (isTauri && unlisten) await portraits;
          if (signal.aborted) break;
          if (partial) data.failed++;
        } catch {
          if (signal.aborted) break;
          data.failed++;
        } finally {
          if (!signal.aborted) done = undefined;
        }
        position++;
        report();
      }
    } finally {
      await stopPromise;
      signal.removeEventListener("abort", stop);
      unlisten?.();
      window.dispatchEvent(new CustomEvent("aster:music-library-refreshed", { detail: { missingOnly: id === "artistSearch" } }));
    }
    if (stopFailed) return "error";
    return signal.aborted ? "cancelled" : data.failed ? "warning" : "complete";
  }, origin);
}

export function MusicLibraryRefresh({ id, onClose }: { id: MusicBatch; onClose: () => void }) {
  const job = useBatchQueue(state => state.jobs[id]) as Batch<ScanResult> | undefined;
  useLayoutEffect(() => { showBatch(id); return () => hideBatch(id); }, [id]);
  if (!job) return null;
  const pending = isBatchPending(job.phase);
  const close = () => { hideBatch(id); onClose(); };
  const result = job.data;
  const actions: AccountAction[] = pending ? [
    { id: "background", icon: "back", label: t("Continue in background"), run: close },
    ...(job.phase === "stopping" ? [] : [{ id: "cancel", icon: "cancel" as const, label: t("Cancel"), run: () => cancelBatch(id) }]),
  ] : [];
  const status = job.phase === "queued" ? queuedDescription() : job.phase === "cancelled" ? t("Operation cancelled")
    : !pending && job.phase !== "error" ? t("{n} tracks in the music library", { n: result.tracks }) : undefined;
  return <AccountCard title={t(job.title)} compact connected={job.phase === "complete"} status={status}
    feedback={job.error || (result.failed ? t("Could not completely scan {n} music folders", { n: result.failed }) : undefined)}
    actions={actions} onClose={close} backLabel={pending ? "Continue in background" : "Back"}>
    {!pending && result.artists > 0 && <p className="keyflow-note">{t("Artist portraits available: {found} / {total}", { found: result.found, total: result.artists })}</p>}
    {job.phase === "running" && <>
      {job.total > 1 && <p className="keyflow-note">{t("Music folder {current} of {total}", { current: Math.min(job.done + 1, job.total), total: job.total })}</p>}
      <MusicScanStatus progress={result.progress} waiting />
    </>}
    {job.phase === "stopping" && <p className="keyflow-note" role="status">{t("Cancelling…")}</p>}
  </AccountCard>;
}
