import { listen } from "@tauri-apps/api/event";
import { activityProgress, downloadRate, trackActivityTransfer, useActivityTransfers, type DownloadSample } from "./activityTransfers";
import { api, isTauri } from "./api";
import { useCountdown } from "./countdown";
import { errorText, t } from "./i18n";
import { toast, useStore } from "./store";
import type { Game } from "./types";
import { fileInUseLabel, size, timeLeft } from "./util";

/** `phase`: "verifying" while the copy is checked, "fileInUse" while a file another program holds is waited for. */
type MoveProgress = { id: string; copied: number; total: number; phase?: "verifying" | "fileInUse"; retryAt?: number };
const EVENT = "aster:game-move-progress";

function onProgress(handle: (progress: MoveProgress) => void): Promise<() => void> {
  if (isTauri) return listen<MoveProgress>(EVENT, ({ payload }) => handle(payload));
  const listener = (event: Event) => handle((event as CustomEvent<MoveProgress>).detail);
  window.addEventListener(EVENT, listener);
  return Promise.resolve(() => window.removeEventListener(EVENT, listener));
}

const jobId = (id: string) => `move:${id}`;
export const useMovingGames = () => useActivityTransfers((state) =>
  Object.keys(state.jobs).filter((id) => id.startsWith("move:")).map((id) => id.slice(5)).join("\n"));

/** What a move is doing, in the words its row, its page and the Home show. */
export function moveLabel(job: { state: string; phase?: "verifying" | "fileInUse"; retryAt?: number }, now = Date.now()) {
  if (job.state === "stopping") return t("Canceling…");
  if (job.phase === "fileInUse") return fileInUseLabel(job.retryAt, now);
  if (job.phase === "verifying") return t("Verifying files…");
  return job.state === "processing" ? t("Finishing…") : t("Moving…");
}

/** A game's move as its page and the Home show it: what it is doing with its share done, or nothing. */
export function useGameMove(id: string | null | undefined) {
  // A plain number keeps the selector stable: -1 none, else the percent, plus 1000 while canceling.
  const code = useActivityTransfers((state) => {
    const job = id ? state.jobs[jobId(id)] : undefined;
    if (!job) return -1;
    const share = job.progress && job.progress.total > 0 ? job.progress.done / job.progress.total : 0;
    return Math.min(99, Math.floor(share * 100)) + (job.state === "stopping" ? 1000 : 0);
  });
  const phase = useActivityTransfers((state) => id ? state.jobs[jobId(id)]?.phase : undefined);
  const retryAt = useActivityTransfers((state) => id ? state.jobs[jobId(id)]?.retryAt : undefined);
  const processing = useActivityTransfers((state) => id ? state.jobs[jobId(id)]?.state === "processing" : false);
  useCountdown(phase === "fileInUse" ? retryAt : undefined);
  if (code < 0) return undefined;
  const stopping = code >= 1000;
  const state = stopping ? "stopping" : processing ? "processing" : "running";
  return { percent: code % 1000, stopping, label: moveLabel({ state, phase, retryAt }) };
}

const canceled = new Set<string>();

/** Stops a move: the game stays in its folder and the destination keeps nothing of it. */
export function cancelGameMove(id: string) {
  const job = useActivityTransfers.getState().jobs[jobId(id)];
  if (!job || job.state === "stopping") return;
  canceled.add(id);
  useActivityTransfers.setState(({ jobs }) => ({ jobs: { ...jobs, [job.id]: { ...job, state: "stopping", secondary: t("Canceling…"), speed: undefined, action: undefined } } }));
  void api.cancelGameMove(id).catch(() => false);
}

/** Moves a game to `destination`, with its row in Activities (the RS menu) showing the game's square cover,
 *  speed and time left, and «Moving…» with a cancel button on its page and the Home. */
export async function moveGame(game: Game, destination: string) {
  if (useActivityTransfers.getState().jobs[jobId(game.id)]) return;
  canceled.delete(game.id);
  const transfer = trackActivityTransfer({
    id: jobId(game.id), kind: "batch", state: "queued", title: game.name, gameId: game.id,
    icon: "move-games", image: game.art.squareCover?.[0] ?? game.art.cover[0], secondary: t("Moving…"),
    open: () => useStore.setState({ detailsId: game.id, overlay: null }),
    action: { kind: "cancel", run: () => cancelGameMove(game.id), confirmation: {
      title: t("Cancel the move?"), description: t("The game stays where it is now."),
    } },
  });
  const started = performance.now();
  let previous: DownloadSample | undefined;
  let speed: number | undefined;
  const stop = await onProgress((progress) => {
    if (progress.id !== game.id || canceled.has(game.id)) return;
    // A wait for a file in use keeps the bar where it was; the check of the copy fills it.
    if (progress.phase === "fileInUse") {
      speed = undefined;
      previous = undefined;
      return transfer.update({ state: "running", phase: "fileInUse", retryAt: progress.retryAt, speed: undefined,
        secondary: fileInUseLabel(progress.retryAt) });
    }
    if (progress.phase === "verifying") {
      return transfer.update({ state: "processing", phase: "verifying", retryAt: undefined, speed: undefined,
        progress: activityProgress(progress.total, progress.total, "bytes"), secondary: t("Verifying files…") });
    }
    const sample = { received: progress.copied, elapsedMs: performance.now() - started };
    const rate = downloadRate(previous, sample);
    if (rate) speed = speed ? speed * .7 + rate * .3 : rate;
    previous = sample;
    const done = progress.copied >= progress.total;
    const left = speed && !done ? (progress.total - progress.copied) / speed : undefined;
    transfer.update({
      state: done ? "processing" : "running", phase: undefined, retryAt: undefined,
      progress: activityProgress(progress.copied, progress.total, "bytes"),
      speed: done ? undefined : speed,
      secondary: done ? t("Finishing…") : [t("{done} of {total}", { done: size(progress.copied), total: size(progress.total) }),
        left !== undefined ? timeLeft(left) : ""].filter(Boolean).join(" · "),
    });
  });
  try {
    transfer.update({ state: "running" });
    await api.moveInstalledGame(game.id, destination);
    toast(t("{name} moved", { name: game.name }), "info", "installs", game.id);
  } catch (error) {
    // A cancel the player asked for says nothing more: the game is simply where it was.
    if (!canceled.has(game.id)) toast(t("Couldn't move {name}: {error}", { name: game.name, error: errorText(error) }), "warn", "installs", game.id);
  } finally {
    canceled.delete(game.id);
    stop();
    transfer.finish();
  }
}

/** Moves games one at a time, each with its row in Activities. */
export async function moveGames(games: Game[], destination: string) {
  for (const game of games) await moveGame(game, destination);
}
