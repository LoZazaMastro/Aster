import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./api";
import { trackActivityTransfer } from "./activityTransfers";
import { t } from "./i18n";
import { openAsterSettings } from "./settingsRoute";

export type BackupInfo = {
  path: string;
  timestamp: number;
  artworkCount: number;
  curtainCount: number;
  assetCount: number;
};

function reportBackup(action: "create" | "restore", task: () => Promise<BackupInfo>) {
  const icon = action === "create" ? "backup-create" : "backup-restore";
  const transfer = trackActivityTransfer({ id: `backup:${crypto.randomUUID()}`, kind: "backup", state: "processing", icon,
    title: t(action === "create" ? "Creating backup…" : "Restoring backup…"),
    open: () => openAsterSettings("system", icon) });
  return task().finally(transfer.finish);
}

export function createAsterBackup(destination: string) {
  return reportBackup("create", () => invoke<BackupInfo>("create_aster_backup", { destination }));
}

export function inspectAsterBackup(path: string) {
  return invoke<BackupInfo>("inspect_aster_backup", { path });
}

export function restoreAsterBackup(path: string) {
  return reportBackup("restore", () => invoke<BackupInfo>("restore_aster_backup", { path }));
}

export function findAsterBackup() {
  return isTauri ? invoke<BackupInfo | null>("find_aster_backup") : Promise.resolve(null);
}
