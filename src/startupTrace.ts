import { api, isTauri } from "./api";

const emitted = new Set<string>();
const shellMilestones = new Set([
  "module-ready", "settings", "cached-library", "running-games", "accounts", "initial-state-ready", "update-check",
  "update-waiting", "update-complete", "library-enrichment", "library-scan", "library-ready", "gaming-mode-status",
  "stremio-status", "music-status", "services-ready", "welcome-motion-start", "welcome-ready", "welcome-finished",
  "update-transfer-started", "update-transfer-half", "update-transfer-complete",
]);

export function startupMark(phase: string, started?: number, outcome?: "ok" | "error") {
  if (!isTauri || emitted.has(phase)) return;
  emitted.add(phase);
  const now = performance.now();
  const measured = started === undefined ? "" : ` duration_ms=${Math.round(now - started)} outcome=${outcome}`;
  api.log("info", `startup web ${phase} elapsed_ms=${Math.round(now)}${measured}`);
  if ((window as Window & { __ASTER_SHELL_BOOTSTRAP__?: boolean }).__ASTER_SHELL_BOOTSTRAP__ && shellMilestones.has(phase)) {
    void import("@tauri-apps/api/core").then(({ invoke }) => invoke("aster_shell_boot_progress", { milestone: phase })).catch(() => {});
  }
}

export async function measureStartup<T>(phase: string, task: () => Promise<T>): Promise<T> {
  const started = performance.now();
  let outcome: "ok" | "error" = "error";
  try {
    const result = await task();
    outcome = "ok";
    return result;
  } finally {
    startupMark(phase, started, outcome);
  }
}
