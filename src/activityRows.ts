import { useEffect, useReducer } from "react";
import { activityProgress, steamGameplayHold, useActivityTransfers, type ActivityRow, type ActivityState } from "./activityTransfers";
import { batchRoutes, cancelBatch, useBatchQueue } from "./backgroundBatches";
import { actCinemaDownload, cinemaDownloadName, useCinemaDownloadActivity } from "./cinemaState";
import { texturePhaseText, useTextureJob } from "./emulator";
import { errorText, t } from "./i18n";
import { openAsterSettings } from "./settingsRoute";
import { cancelInstall, gameById, pauseSteamTransfer, resumeSteamTransfer, toast, useStore } from "./store";
import { canStopLauncherWait, launcherInstallStatus, openInstallClient, stopLauncherWaitPrompt } from "./storeInstall";
import { downloadComplete, fileInUseLabel, installBarPercent, installLabel } from "./util";
import { soonest, useCountdown } from "./countdown";

export type { ActivityRow } from "./activityTransfers";

const installPhases: Partial<Record<string, ActivityState>> = {
  pending: "queued", client: "queued", downloading: "running", installing: "processing", paused: "paused", canceling: "stopping",
};

export function useActivityRows(): ActivityRow[] {
  const installs = useStore((state) => state.installs);
  const running = useStore((state) => state.running);
  const scanning = useStore((state) => state.scanning);
  const cinema = useCinemaDownloadActivity((state) => state.jobs);
  const { order, jobs } = useBatchQueue();
  const transfers = useActivityTransfers((state) => state.jobs);
  const texture = useTextureJob((state) => state.job);
  const rows: ActivityRow[] = [];
  const now = Date.now();
  const idleAfter = 15_000;
  let recheckAt = Infinity;

  for (const install of Object.values(installs)) {
    const complete = install.state === "downloading" && install.total > 0 && downloadComplete(install);
    const state = complete ? "processing" : installPhases[install.state];
    if (!state) continue;
    const game = gameById(install.id);
    const source = game?.source ?? install.id.split(":", 1)[0];
    const handlesCancel = game && source !== "steam" && (game.managedInstall || source === "xbox" || install.id.startsWith("gamepass:"));
    const canStopWaiting = game && canStopLauncherWait(game, install);
    const openClient = () => openInstallClient(install.id).catch((error) => toast(errorText(error), "warn"));
    const openGame = () => useStore.setState({ detailsId: install.id, overlay: null });
    const waitingForUpdate = source !== "steam" && (install.update || source === "xbox" && game?.installed) && install.state === "pending";
    // A requeued Steam download can retain a partial counter. Keep its
    // progress visible without inferring why it stopped or losing its position.
    const interrupted = source === "steam" && install.state === "pending"
      && install.downloaded > 0 && install.downloaded < install.total;
    const applying = source === "steam" && install.state === "installing" && installBarPercent(install) !== undefined;
    const playing = !complete && source === "steam" && running.some((r) =>
      r.detected && r.id !== install.id && r.id.startsWith("steam:"));
    const hold = steamGameplayHold(install, playing, now, idleAfter);
    if (playing && !hold && install.state === "downloading" && install.at) {
      recheckAt = Math.min(recheckAt, install.at + idleAfter);
    }
    rows.push({
      id: `install:${install.id}`, kind: "install", gameId: game?.id, state,
      icon: "install-start", image: game?.art.squareCover?.[0] ?? game?.art.cover[0],
      title: game?.name ?? t("Install"), secondary: hold === "paused" ? t("Paused while a game is running")
        : hold === "idle" ? t("No progress while a game is running")
        : waitingForUpdate && !install.queuePosition ? t("Update queued") : (game && launcherInstallStatus(game, install)) ?? installLabel(install),
      // No speed while the store checks files or waits to try again: nothing is coming down.
      speed: state === "running" && !hold && !install.phase ? install.speed || undefined : undefined,
      idle: hold === "idle",
      progress: (state === "queued" && !interrupted) || (state === "processing" && !applying) ? undefined : activityProgress(install.downloaded, install.total, "bytes")
        ?? (install.percent > 0 ? activityProgress(install.percent, 100, "percent") : undefined),
      open: game || source === "steam" ? openGame : openClient,
      resume: source === "steam" && install.steamControls && install.state === "paused" ? () => resumeSteamTransfer(install.id) : undefined,
      action: source === "steam" ? (install.steamControls && state === "running"
        ? { kind: "pause", run: () => pauseSteamTransfer(install.id) } : undefined)
        : state === "stopping" ? undefined : canStopWaiting ? {
        kind: "cancel", run: () => cancelInstall(game), confirmation: stopLauncherWaitPrompt(game.source),
      } : handlesCancel ? { kind: "cancel", run: () => cancelInstall(game) }
        : ["gog", "itch", "battlenet", "ea", "ubisoft"].includes(source) ? { kind: "open-client", run: openClient } : undefined,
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
      downloading: job.downloading,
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
  // Identical byte reports do not publish another store update.
  const [, recheck] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    if (!Number.isFinite(recheckAt)) return;
    const timer = window.setTimeout(recheck, Math.max(1, recheckAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [recheckAt]);
  // A wait to try again counts down in its row, for a download and for a move alike.
  const moves = Object.values(transfers);
  useCountdown(soonest([
    ...Object.values(installs).map((install) => install.phase === "retrying" ? install.retryAt : undefined),
    ...moves.map((row) => row.phase === "fileInUse" ? row.retryAt : undefined),
  ]));
  return [...rows, ...moves.map((row) => row.phase === "fileInUse" ? { ...row, secondary: fileInUseLabel(row.retryAt) } : row)];
}
