import { activityProgress, useActivityTransfers, type ActivityRow, type ActivityState } from "./activityTransfers";
import { batchRoutes, cancelBatch, useBatchQueue } from "./backgroundBatches";
import { actCinemaDownload, cinemaDownloadName, useCinemaDownloadActivity } from "./cinemaState";
import { texturePhaseText, useTextureJob } from "./emulator";
import { errorText, t } from "./i18n";
import { openAsterSettings } from "./settingsRoute";
import { cancelInstall, gameById, resumeSteamTransfer, toast, useStore } from "./store";
import { canStopLauncherWait, launcherInstallStatus, openInstallClient, stopLauncherWaitPrompt } from "./storeInstall";
import { installLabel } from "./util";

export type { ActivityRow } from "./activityTransfers";

const installPhases: Partial<Record<string, ActivityState>> = {
  pending: "queued", client: "queued", downloading: "running", installing: "processing", paused: "paused", canceling: "stopping",
};

export function useActivityRows(): ActivityRow[] {
  const installs = useStore((state) => state.installs);
  const scanning = useStore((state) => state.scanning);
  const cinema = useCinemaDownloadActivity((state) => state.jobs);
  const { order, jobs } = useBatchQueue();
  const transfers = useActivityTransfers((state) => state.jobs);
  const texture = useTextureJob((state) => state.job);
  const rows: ActivityRow[] = [];

  for (const install of Object.values(installs)) {
    const state = installPhases[install.state];
    if (!state) continue;
    const game = gameById(install.id);
    const source = game?.source ?? install.id.split(":", 1)[0];
    const handlesCancel = game && source !== "steam" && (game.managedInstall || source === "xbox" || install.id.startsWith("gamepass:"));
    const canStopWaiting = game && canStopLauncherWait(game, install);
    const openClient = () => openInstallClient(install.id).catch((error) => toast(errorText(error), "warn"));
    const openGame = () => useStore.setState({ detailsId: install.id, overlay: null });
    const waitingForUpdate = (install.update || source === "xbox" && game?.installed) && install.state === "pending";
    rows.push({
      id: `install:${install.id}`, kind: "install", gameId: game?.id, state,
      icon: "install-start", image: game?.art.squareCover?.[0] ?? game?.art.cover[0],
      title: game?.name ?? t("Install"), secondary: waitingForUpdate ? t("Update queued") : (game && launcherInstallStatus(game, install)) ?? installLabel(install), speed: install.speed || undefined,
      progress: activityProgress(install.downloaded, install.total, "bytes")
        ?? (install.percent > 0 && state !== "queued" ? activityProgress(install.percent, 100, "percent") : undefined),
      open: game ? openGame : openClient,
      resume: source === "steam" && install.state === "paused" ? () => resumeSteamTransfer(install.id) : undefined,
      action: state === "stopping" ? undefined : canStopWaiting ? {
        kind: "cancel", run: () => cancelInstall(game), confirmation: stopLauncherWaitPrompt(game.source),
      } : handlesCancel ? { kind: "cancel", run: () => cancelInstall(game) }
        : ["steam", "gog", "itch", "battlenet", "ea", "ubisoft"].includes(source) ? { kind: "open-client", run: openClient } : undefined,
    });
  }

  for (const job of cinema) {
    const state = job.status === "queued" ? "queued" : job.status === "paused" ? "paused" : "running";
    rows.push({
      id: `stremio:${job.id}`, kind: "stremio", state, title: cinemaDownloadName(job),
      icon: "stremio-cache", image: job.artwork?.thumbnail || job.artwork?.poster || job.media?.thumbnail || job.media?.poster,
      secondary: t(job.status === "paused" ? "Paused" : job.status === "queued" ? "Queued" : "Downloading…"),
      progress: activityProgress(job.received, job.total, "bytes"), speed: job.speed || undefined,
      open: () => {
        useCinemaDownloadActivity.setState((current) => ({ openDownloads: current.openDownloads + 1 }));
        useStore.setState({ view: "streaming", overlay: null, detailsId: null, detailsBackToSearch: false, resumeSearch: false, mediaFromHome: false, mediaFolderId: null });
      },
      action: { kind: "cancel", run: () => actCinemaDownload(job.id, "cancel") },
    });
  }

  for (const id of order) {
    const job = jobs[id];
    // Andrea, 11 Dec (E65): while a batch runs, its RS row says what is happening, not the Settings row.
    const title = id === "texturesDownload" ? "Downloading the Texture Packs" : job?.title;
    if (!job || !["queued", "running", "stopping"].includes(job.phase)) continue;
    const [category, rowId] = batchRoutes[id];
    const state = job.phase as "queued" | "running" | "stopping";
    // Andrea, 14 Dec: while «Download every Texture Pack» runs, its row reads as the one in «Manage Texture
    // Packs»: next to the game the percentage, the speed at the top right, and the bar is the pack being downloaded.
    const pack = id === "texturesDownload" && state === "running" && job.download && texture?.id === job.download.gameId ? texture : undefined;
    if (pack) {
      const percent = pack.total > 0 ? Math.min(100, Math.floor(100 * pack.received / pack.total)) : undefined;
      rows.push({
        id: `batch:${id}`, kind: "batch", icon: rowId, title: t(title ?? ""), state, gameId: job.download!.gameId,
        // The speed stands at the top right, as on a game being installed.
        speed: pack.phase === "download" ? pack.speed : undefined,
        secondary: [job.download!.title, ...(pack.phase === "download" ? [percent === undefined ? "" : `${percent}%`]
          : [texturePhaseText(pack.phase)])].filter(Boolean).join(" · "),
        progress: pack.phase === "download" ? activityProgress(pack.received, pack.total, "bytes") : undefined,
        open: () => openAsterSettings(category, rowId, id),
        action: { kind: "cancel", run: () => cancelBatch(id) },
      });
      continue;
    }
    rows.push({
      id: `batch:${id}`, kind: "batch", icon: rowId, title: t(title ?? ""), state,
      gameId: state === "running" ? job.download?.gameId : undefined,
      progress: activityProgress(job.done, job.total, "items"), secondary: job.detail, download: state === "running" ? job.download : undefined,
      open: () => openAsterSettings(category, rowId, id),
      action: state === "stopping" ? undefined : { kind: "cancel", run: () => cancelBatch(id) },
    });
  }

  if (scanning) rows.push({
    id: "cache:library", kind: "cache", state: "running", icon: "rescan", title: t("Refresh library"),
    secondary: t("Scanning…"), open: () => openAsterSettings("library", "rescan"),
  });
  return [...rows, ...Object.values(transfers)];
}
