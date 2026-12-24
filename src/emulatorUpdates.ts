import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { activityProgress, downloadRate, trackActivityTransfer, type DownloadSample } from "./activityTransfers";
import { activityEmulator, emulatorPresets } from "./emulator";
import { t } from "./i18n";
import { openAsterSettings } from "./settingsRoute";
import { rescan, useStore } from "./store";
import type { Settings } from "./types";

/** One emulator's update (or an install Aster started by itself), from emulator_portable.rs. */
type EmulatorUpdate = {
  preset: string;
  phase: "download" | "install" | "done" | "cancelled" | "waiting" | "failed";
  received: number;
  total: number;
  version: string;
  cancellable: boolean;
};

const ENDED = new Set<EmulatorUpdate["phase"]>(["done", "cancelled", "waiting", "failed"]);

const phaseText = (phase: EmulatorUpdate["phase"]) => phase === "download" ? t("Downloading the update")
  : t("Installing the update");

/**
 * At each start Aster brings every emulator it installed up to date in the background. Each one shows
 * in the RS menu as a row of its own, like a game update: its download with speed and progress, then
 * its installation, and a way to stop it while it downloads.
 */
let started = false;
export function followEmulatorUpdates() {
  if (started || !("__TAURI_INTERNALS__" in window)) return;
  started = true;
  const rows = new Map<string, { transfer: ReturnType<typeof trackActivityTransfer>; sample?: DownloadSample; speed?: number; began: number }>();
  void listen<EmulatorUpdate>("aster:emulator-update", ({ payload }) => {
    const id = `emulator-update:${payload.preset}`;
    let row = rows.get(id);
    if (ENDED.has(payload.phase)) {
      row?.transfer.finish();
      rows.delete(id);
      return;
    }
    if (!row) {
      const name = emulatorPresets.find(item => item.id === payload.preset)?.name ?? payload.preset;
      row = { began: performance.now(), transfer: trackActivityTransfer({ id, kind: "batch", state: "queued", title: t("Updating {name}", { name }), icon: "emulator",
        emulator: activityEmulator(payload.preset),
        open: () => { if (useStore.getState().view !== "settings") openAsterSettings("emulation"); } }) };
      rows.set(id, row);
    }
    const now = { received: payload.received, elapsedMs: performance.now() - row.began };
    if (payload.phase === "download") {
      const rate = downloadRate(row.sample, now);
      if (!row.sample || now.elapsedMs - row.sample.elapsedMs >= 100) {
        row.speed = rate === undefined || row.speed === undefined ? rate : row.speed * .7 + rate * .3;
        row.sample = now;
      }
    } else {
      row.sample = undefined;
      row.speed = undefined;
    }
    const preset = payload.preset;
    const name = emulatorPresets.find(item => item.id === preset)?.name ?? preset;
    row.transfer.update({
      state: payload.phase === "download" ? "running" : "processing",
      secondary: phaseText(payload.phase),
      speed: row.speed,
      progress: payload.phase === "download" ? activityProgress(payload.received, payload.total, "bytes") : undefined,
      action: payload.cancellable ? { kind: "cancel", run: () => { void invoke("emulator_update_cancel", { preset }); },
        confirmation: { title: t("Stop the {name} update?", { name }), description: t("It starts again at the next start of Aster.") } } : undefined,
    });
  }).catch(() => { started = false; });

  // The original Xbox games moved from xemu to xbased in the background: the emulator list and the
  // library are read again, so Settings and the games show xbased at once.
  void listen("aster:xbox-moved-to-xbased", async () => {
    void import("./components/XboxSavesNotice").then(({ readXboxSavesNote }) => readXboxSavesNote());
    const saved = await invoke<Settings>("get_settings").catch(() => undefined);
    const profiles = saved?.aster?.emulatorProfiles;
    if (profiles) {
      useStore.setState(({ settings }) => settings ? { settings: { ...settings, aster: { ...settings.aster, emulatorProfiles: profiles } } } : {});
    }
    void rescan(true, true);
  }).catch(() => {});
}
