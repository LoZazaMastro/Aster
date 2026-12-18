import { useLayoutEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "../api";
import { cancelCoverBatch, refreshCoverBatch, type CoverBatchProgress, type CoverBatchVariant } from "../asterApi";
import { cancelBatch, enqueueBatch, hideBatch, isBatchPending, queuedDescription, showBatch, useBatchQueue, type Batch } from "../backgroundBatches";
import { errorText, t } from "../i18n";
import type { AccountAction } from "./AccountCard";
import { BatchDialog } from "./BatchDialog";
import type { ActivityOrigin } from "../activityFlights";

export const coverBatchTitle: Record<CoverBatchVariant, string> = {
  vertical: "Download missing vertical covers", square: "Download missing square covers",
  logo: "Download missing logos", hero: "Download missing backgrounds",
  curtain: "Download launch screen backgrounds",
};
const ids = { vertical: "coverVertical", square: "coverSquare", logo: "missingLogos", hero: "missingBackgrounds", curtain: "curtainBackgrounds" } as const;

function summarize(progress: CoverBatchProgress) {
  const found = progress.variant === "logo" || progress.variant === "hero" || progress.variant === "curtain";
  return [
    t(found ? "{updated} recovered" : "{updated} updated", { updated: progress.updated }),
    t("{available} already available", { available: progress.alreadyAvailable ?? progress.skipped ?? 0 }),
    t("{protected} manual choices kept", { protected: progress.protected ?? 0 }),
    t("No match found for {missing}", { missing: progress.missing }),
    progress.failed === 1 ? t("1 error") : t("{failed} errors", { failed: progress.failed }),
    ...(progress.unavailableSources?.length ? [t("Skipped because an API key is missing: {providers}", { providers: progress.unavailableSources.join(", ") })] : []),
  ].join(" · ");
}

export function startCoverBatch(variant: CoverBatchVariant, resume = false, installedOnly?: boolean, origin?: ActivityOrigin) {
  enqueueBatch<CoverBatchProgress | undefined>(ids[variant], coverBatchTitle[variant], undefined, async ({ signal, update }) => {
    if (!isTauri) throw new Error("Cover updates are available in the desktop app.");
    const report = (p: CoverBatchProgress) => update({ data: p, done: p.checked, total: p.total, detail: summarize(p) });
    if (!resume) {
      const saved = await refreshCoverBatch(variant, "inspect", "inspect", installedOnly);
      if (signal.aborted) return "cancelled";
      if (saved.resumable) { report(saved); return "paused"; }
    }
    const requestId = crypto.randomUUID();
    const unlisten = await listen<CoverBatchProgress>("cover-batch-progress", ({ payload }) => {
      if (payload.variant === variant) report(payload);
    });
    let finished = false;
    let retry: number | undefined;
    const stop = async () => {
      try {
        if (!await cancelCoverBatch(requestId) && !finished) retry = window.setTimeout(() => void stop(), 120);
      } catch (error) { if (!finished) update({ error: errorText(error) }); }
    };
    try {
      if (signal.aborted) return "cancelled";
      signal.addEventListener("abort", stop, { once: true });
      const p = await refreshCoverBatch(variant, requestId, resume ? "resume" : "start", installedOnly);
      report(p);
      if (p.resumable) return "paused";
      if (p.cancelled) return "cancelled";
      return p.failed ? "warning" : "complete";
    } finally {
      finished = true;
      signal.removeEventListener("abort", stop);
      clearTimeout(retry);
      unlisten();
    }
  }, resume ? undefined : origin);
}

export function CoverBatch({ variant, ask = false, origin, onClose }: {
  variant: CoverBatchVariant; ask?: boolean; origin?: ActivityOrigin; onClose: () => void;
}) {
  const id = ids[variant];
  const job = useBatchQueue((s) => s.jobs[id]) as Batch<CoverBatchProgress | undefined> | undefined;
  const [asking, setAsking] = useState(() => ask && !isBatchPending(job?.phase));
  useLayoutEffect(() => { showBatch(id); return () => hideBatch(id); }, [id]);
  const close = () => { hideBatch(id); onClose(); };
  if (asking) {
    const choose = (installedOnly: boolean) => {
      setAsking(false);
      startCoverBatch(variant, false, installedOnly, origin);
    };
    return <BatchDialog key="scope" title={t(coverBatchTitle[variant])}
      status={t("Which games should receive launch screen backgrounds?")}
      actions={[
        { id: "installed", icon: "installed", label: t("Installed games only"), run: () => choose(true) },
        { id: "all", icon: "library", label: t("All games"), run: () => choose(false) },
      ]} onClose={close} />;
  }
  if (!job) return null;
  const p = job.data;
  const pending = isBatchPending(job.phase);
  const background = variant === "hero" || variant === "curtain";
  const status = job.phase === "queued" ? queuedDescription()
    : job.phase === "error" ? "" : job.phase === "complete" || job.phase === "warning"
    ? t(p?.updated ? "Artwork update results" : variant === "logo" ? "No new logos found"
      : background ? "No new backgrounds found" : "No covers updated")
    : job.phase === "cancelled" ? t("Artwork update cancelled")
    : job.phase === "stopping" ? t("Cancelling artwork update…")
    : job.phase === "paused" ? t("Artwork update interrupted")
    : p ? t("Checked {checked} of {total}", { checked: p.checked, total: p.total })
    : t(variant === "logo" ? "Starting logo search…" : background ? "Starting background search…" : "Starting cover update…");
  const actions: AccountAction[] = pending ? [
    { id: "background", icon: "back", label: t("Continue in background"), run: close },
    ...(job.phase === "stopping" ? [] : [{ id: "cancel", icon: "cancel" as const, label: t("Cancel"), run: () => cancelBatch(id) }]),
  ] : [
    ...(job.phase === "paused" ? [{ id: "resume", icon: "sync" as const, label: t("Resume artwork update"), run: () => startCoverBatch(variant, true, p?.installedOnly) }] : []),
  ];
  return <BatchDialog title={t(job.title)} status={status} summary={job.detail} actions={actions}
    progress={job.total > 0 ? { done: job.done, total: job.total } : pending && job.phase !== "queued" ? true : undefined}
    onClose={close} backLabel={pending ? "Continue in background" : undefined} completed={job.phase === "complete"}
    error={job.error || (!pending && p?.issues?.map(issue => [issue.title, issue.provider, errorText(issue.reason)].filter(Boolean).join(" — ")).join("\n")) || undefined} />;
}
