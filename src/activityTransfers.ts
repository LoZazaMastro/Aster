import { create } from "zustand";

export type ActivityState = "queued" | "running" | "processing" | "paused" | "stopping";
export type ActivityProgress = { done: number; total: number; unit: "bytes" | "items" | "percent" };
/** `gameId`: the game the download is for, so the RS menu shows its square cover (Andrea, 14 Dec). */
export type ActivityDownload = { title: string; speed?: number; gameId?: string };
export type DownloadSample = { received: number; elapsedMs: number };

export function downloadRate(previous: DownloadSample | undefined, current: DownloadSample): number | undefined {
  if (!previous || !Number.isFinite(current.elapsedMs) || !Number.isFinite(current.received)) return undefined;
  const duration = current.elapsedMs - previous.elapsedMs;
  const bytes = current.received - previous.received;
  return duration > 0 && bytes > 0 ? bytes * 1000 / duration : undefined;
}

export type ActivityAction = {
  kind: "cancel" | "pause" | "resume" | "open-client";
  run: () => void | Promise<void>;
  confirmation?: { title: string; description: string };
};
export type ActivityRow = {
  id: string;
  kind: "install" | "uninstall" | "stremio" | "batch" | "theme" | "soundbite" | "backup" | "cache";
  title: string;
  state: ActivityState;
  progress?: ActivityProgress;
  idle?: boolean;
  gameId?: string;
  icon?: string;
  /** The emulator the row is about (its preset id): the row shows that emulator's own logo. */
  emulator?: string;
  image?: string;
  secondary?: string;
  speed?: number;
  download?: ActivityDownload;
  downloading?: boolean;
  /** A move's step beyond copying: checking the copy, or waiting for a file another program holds. */
  phase?: "verifying" | "fileInUse";
  /** While "fileInUse": when the next try starts (Unix ms), for the countdown. */
  retryAt?: number;
  open: () => void;
  /** A resumes instead of opening: a download its store has paused. */
  resume?: () => void;
  action?: ActivityAction;
};

// For UI-started transfers whose ownership otherwise lives in a dialog.
export const useActivityTransfers = create<{ jobs: Record<string, ActivityRow> }>(() => ({ jobs: {} }));

export function trackActivityTransfer(job: ActivityRow) {
  useActivityTransfers.setState(({ jobs }) => ({ jobs: { ...jobs, [job.id]: job } }));
  return {
    update(patch: Partial<Omit<ActivityRow, "id" | "kind">>) {
      useActivityTransfers.setState(({ jobs }) => {
        const previous = jobs[job.id];
        return previous ? { jobs: { ...jobs, [job.id]: { ...previous, ...patch } } } : {};
      });
    },
    finish() {
      useActivityTransfers.setState(({ jobs }) => {
        const { [job.id]: _, ...remaining } = jobs;
        return { jobs: remaining };
      });
    },
  };
}

export function activityProgress(done: number, total: number | null | undefined, unit: ActivityProgress["unit"]): ActivityProgress | undefined {
  if (total == null || !Number.isFinite(total) || total <= 0 || !Number.isFinite(done) || done < 0) return undefined;
  return { done: Math.min(total, done), total, unit };
}

// Report concurrent play without assuming it caused a pause.
export type GameplayHold = "paused" | "idle" | undefined;
export function steamGameplayHold(p: { id: string; state: string; at?: number; queuePosition?: number }, playing: boolean, now: number, stallMs = 15_000): GameplayHold {
  if (!playing || !p.id.startsWith("steam:")) return undefined;
  if (p.state === "paused") return "paused";
  // Pending also covers preparation, allocation and stopping. It does not prove a stall.
  if (p.state === "downloading" && p.at && now - p.at >= stallMs) return "idle";
  return undefined;
}
