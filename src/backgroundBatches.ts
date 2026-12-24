import { create } from "zustand";
import { finishBatchNotice } from "./batchCompletion";
import type { ActivityDownload } from "./activityTransfers";
import { errorText, t } from "./i18n";
import { rememberActivityOrigin, type ActivityOrigin } from "./activityFlights";

export const batchRoutes = {
  artistSearch: ["music", "artist-search"],
  refreshMusic: ["music", "music-refresh"],
  gameThemesStream: ["gameThemes", "game-themes-stream"],
  gameThemesDownload: ["gameThemes", "game-themes-download"],
  gameSoundbitesDownload: ["gameThemes", "game-soundbites-download"],
  coverVertical: ["artwork", "refresh-vertical-covers"],
  coverSquare: ["artwork", "refresh-square-covers"],
  missingLogos: ["artwork", "missing-logos"],
  missingBackgrounds: ["artwork", "missing-backgrounds"],
  curtainBackgrounds: ["artwork", "launch-backgrounds"],
  texturesDownload: ["emulation", "emulation-textures-download"],
} as const;
export type BatchId = keyof typeof batchRoutes;
type Outcome = "complete" | "warning" | "error" | "cancelled" | "paused";
type Phase = Outcome | "queued" | "running" | "stopping";
export interface Batch<T = unknown> {
  id: BatchId;
  title: string;
  phase: Phase;
  data: T;
  done: number;
  total: number;
  detail?: string;
  onComplete?: () => void;
  download?: ActivityDownload;
  downloading?: boolean;
  error?: string;
}
interface BatchQueue {
  order: BatchId[];
  jobs: Partial<Record<BatchId, Batch>>;
  foreground: BatchId | null;
}
export const useBatchQueue = create<BatchQueue>(() => ({ order: [], jobs: {}, foreground: null }));
export const isBatchPending = (phase?: Phase) => phase === "queued" || phase === "running" || phase === "stopping";
export function updateBatch<T>(id: BatchId, update: (previous: Batch<T>) => Partial<Batch<T>>) {
  useBatchQueue.setState(({ jobs }) => {
    const current = jobs[id];
    return current ? { jobs: { ...jobs, [id]: { ...current, ...update(current as Batch<T>) } } } : {};
  });
}
export function showBatch(id: BatchId) { useBatchQueue.setState({ foreground: id }); }
export function hideBatch(id: BatchId) {
  if (useBatchQueue.getState().foreground === id) useBatchQueue.setState({ foreground: null });
}

interface Controls<T> {
  signal: AbortSignal;
  update(patch: Partial<Pick<Batch<T>, "data" | "done" | "total" | "detail" | "download" | "downloading" | "error" | "onComplete">>): void;
}
type Work = () => Promise<Outcome>;
type Worker = { run: Work; controller: AbortController };
type Resource = "music-index" | "game-media" | "artwork-iidb" | "texture-packs";
const resources: Record<BatchId, readonly Resource[]> = {
  artistSearch: ["music-index"],
  refreshMusic: ["music-index"],
  gameThemesStream: ["game-media"],
  gameThemesDownload: ["game-media"],
  gameSoundbitesDownload: ["artwork-iidb"],
  coverVertical: ["artwork-iidb"],
  coverSquare: ["artwork-iidb"],
  missingLogos: ["artwork-iidb"],
  missingBackgrounds: ["artwork-iidb"],
  curtainBackgrounds: ["artwork-iidb"],
  texturesDownload: ["texture-packs"],
};
const workers = new Map<BatchId, Worker>();
const running = new Set<BatchId>();

function finish(id: BatchId, phase: Outcome) {
  workers.delete(id);
  running.delete(id);
  useBatchQueue.setState(({ order, jobs }) => {
    const job = jobs[id];
    return { order: order.filter((key) => key !== id), jobs: job ? { ...jobs, [id]: { ...job, phase } } : jobs };
  });
}

async function run(id: BatchId, worker: Worker) {
  running.add(id);
  updateBatch(id, () => ({ phase: "running" }));
  let outcome: Outcome;
  try { outcome = await worker.run(); }
  catch (error) {
    outcome = worker.controller.signal.aborted ? "cancelled" : "error";
    updateBatch(id, () => ({ error: errorText(error instanceof Error ? error.message : error) }));
  }
  const { jobs, foreground } = useBatchQueue.getState();
  const job = jobs[id];
  if (job && (outcome !== "paused" || foreground !== id)) {
    try {
      if (outcome === "complete" && job.onComplete) job.onComplete();
      else finishBatchNotice(t(job.title), foreground === id, outcome === "paused" ? "warning" : outcome, job.error || job.detail);
    }
    catch (error) { console.error("Batch completion feedback", error); }
  }
  finish(id, outcome);
  drain();
}

function drain() {
  const blocked = new Set<Resource>([...running].flatMap((id) => resources[id]));
  for (const id of useBatchQueue.getState().order) {
    const worker = workers.get(id);
    if (!worker || running.has(id)) continue;
    const needed = resources[id];
    const available = !needed.some((resource) => blocked.has(resource));
    // Keep requests in order if they use the same resource. Independent work can start now.
    for (const resource of needed) blocked.add(resource);
    if (available) void run(id, worker);
  }
}

export function enqueueBatch<T>(id: BatchId, title: string, data: T, work: (controls: Controls<T>) => Promise<Outcome>, origin?: ActivityOrigin,
  options?: { background?: boolean; onCancel?: () => void }) {
  if (!options?.background) showBatch(id);
  if (workers.has(id)) return;
  const controller = new AbortController();
  if (options?.onCancel) controller.signal.addEventListener("abort", options.onCancel, { once: true });
  const update: Controls<T>["update"] = (patch) => updateBatch<T>(id, () => patch);
  workers.set(id, { controller, run: () => work({ signal: controller.signal, update }) });
  useBatchQueue.setState(({ order, jobs }) => ({
    order: [...order, id], jobs: { ...jobs, [id]: { id, title, phase: "queued", data, done: 0, total: 0 } },
  }));
  if (origin) rememberActivityOrigin(`batch:${id}`, origin);
  drain();
}

export function cancelBatch(id: BatchId) {
  const { jobs } = useBatchQueue.getState();
  const worker = workers.get(id);
  if (!worker) return;
  if (jobs[id]?.phase === "queued") {
    worker.controller.abort();
    finish(id, "cancelled");
    drain();
  } else if (jobs[id]?.phase === "running") {
    updateBatch(id, () => ({ phase: "stopping" }));
    worker.controller.abort();
  }
}

export function queuedDescription() {
  return t("Queued");
}
