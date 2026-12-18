import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { notify } from "./notifications";

export type InstallProgress = {
  total: number; index: number; title: string;
  phase: "search" | "download" | "install" | "done";
  installed: number; failed: number; restartRequired: boolean; running: boolean;

};

/** The install runs in its own elevated process, so it outlives the page: this follows it from anywhere in Aster. */
export const useWindowsUpdateInstall = create<{ progress: InstallProgress | null; active: boolean }>(() => ({
  progress: null, active: false,
}));

let timer = 0;
let misses = 0;
let polling = false;

function finish(progress: InstallProgress | null) {
  window.clearInterval(timer);
  timer = 0;
  useWindowsUpdateInstall.setState({ progress, active: false });
  if (!progress) return notify({ key: "Windows updates could not be installed" }, "warn", "system");
  if (progress.failed && !progress.installed) notify({ key: "Windows updates could not be installed" }, "warn", "system");
  else if (progress.restartRequired) notify({ key: "Windows updates installed · restart to finish" }, "good", "system");
  else if (progress.failed) notify({ key: "{count} Windows updates installed, {failed} failed", vars: { count: progress.installed, failed: progress.failed } }, "warn", "system");
  else if (progress.installed) notify({ key: "Windows updates installed" }, "good", "system");
}

async function poll() {
  if (polling) return;
  polling = true;
  const currentTimer = timer;
  const progress = await invoke<InstallProgress | null>("windows_update_progress").catch(() => null);
  polling = false;
  if (timer !== currentTimer || !timer) return;
  if (progress?.phase === "done") return finish(progress);
  // The helper needs a moment to start and write its first line; after that, silence means it ended badly.
  if (!progress?.running) {
    if (++misses > 20) finish(null);
    return;
  }
  misses = 0;
  useWindowsUpdateInstall.setState({ progress });
}

function follow() {
  if (timer) return;
  misses = 0;
  useWindowsUpdateInstall.setState({ active: true });
  timer = window.setInterval(() => void poll(), 1500);
}

export async function installWindowsUpdates(drivers: string[]) {
  if (useWindowsUpdateInstall.getState().active) return;
  useWindowsUpdateInstall.setState({ progress: null, active: true });
  try {
    await invoke("windows_update_install", { drivers });
    follow();
  } catch (error) {
    useWindowsUpdateInstall.setState({ active: false });
    throw error;
  }
}

/** An install started before the page was opened, or before Aster was restarted, is picked up again. */
export async function resumeWindowsUpdateInstall() {
  if (timer || useWindowsUpdateInstall.getState().active) return;
  const progress = await invoke<InstallProgress | null>("windows_update_progress").catch(() => null);
  if (useWindowsUpdateInstall.getState().active || !progress?.running) return;
  useWindowsUpdateInstall.setState({ progress });
  follow();
}
