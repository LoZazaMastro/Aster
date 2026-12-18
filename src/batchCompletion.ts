import { gameNoticeMedia } from "./store";
import { t } from "./i18n";
import { notify, TEXTURE_SERVER_UNREACHABLE } from "./notifications";
import { sound } from "./sound";

export type BatchOutcome = "complete" | "warning" | "error" | "cancelled";

const resultText: Record<BatchOutcome, string> = {
  complete: "Operation completed", warning: "Completed with items to check",
  error: "Operation failed", cancelled: "Operation cancelled",
};

export function finishBatchNotice(title: string, foreground: boolean, outcome: BatchOutcome, detail?: string) {
  if (foreground) {
    if (outcome === "complete") sound.success();
    return;
  }
  if (outcome === "warning" && detail === t(TEXTURE_SERVER_UNREACHABLE)) {
    notify({ key: TEXTURE_SERVER_UNREACHABLE }, "warn", "installs");
    return;
  }
  const tone = outcome === "complete" ? "good" : outcome === "cancelled" ? "info" : "warn";
  notify(t(title), tone, "installs", false, { detail: [t(resultText[outcome]), detail].filter(Boolean).join(" · ") });
}

export type ThemeDownloadNotice = { requestId: string; gameId: string; title: string };

export function notifyThemeDownload(download: ThemeDownloadNotice, phase: "pending" | "complete" | "error", detail?: string) {
  const key = phase === "pending" ? "Downloading…" : phase === "complete" ? "Download complete" : "Download error";
  const tone = phase === "pending" ? "info" : phase === "complete" ? "good" : "warn";
  notify({ key }, tone, "installs", false, {
    detail: [download.title, detail].filter(Boolean).join(" · "), eventId: download.requestId, ...gameNoticeMedia({ id: download.gameId }),
  }, "top-right");
}
