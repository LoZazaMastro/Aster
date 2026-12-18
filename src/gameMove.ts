import { listen } from "@tauri-apps/api/event";
import { activityProgress, trackActivityTransfer, useActivityTransfers } from "./activityTransfers";
import { api, isTauri } from "./api";
import { errorText, t } from "./i18n";
import { openAsterSettings } from "./settingsRoute";
import { toast } from "./store";
import type { Game } from "./types";

type MoveProgress = { id: string; copied: number; total: number };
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

/** Moves games Aster installed into `destination`, one at a time, each with its row in Activities. */
export async function moveGames(games: Game[], destination: string) {
  const jobs = useActivityTransfers.getState().jobs;
  const queue = games.filter((game) => !jobs[jobId(game.id)]).map((game) => ({
    game,
    transfer: trackActivityTransfer({
      id: jobId(game.id), kind: "batch", state: "queued", title: t("Move {name}", { name: game.name }), gameId: game.id,
      icon: "move-games", image: game.art.squareCover?.[0] ?? game.art.cover[0],
      open: () => openAsterSettings("library"),
      action: { kind: "cancel", run: () => void api.cancelGameMove(game.id) },
    }),
  }));
  if (!queue.length) return;
  const stop = await onProgress((progress) => {
    queue.find((item) => item.game.id === progress.id)?.transfer.update({
      state: progress.copied >= progress.total ? "processing" : "running",
      progress: activityProgress(progress.copied, progress.total, "bytes"),
    });
  });
  try {
    for (const { game, transfer } of queue) {
      transfer.update({ state: "running" });
      try {
        await api.moveInstalledGame(game.id, destination);
        toast(t("{name} moved", { name: game.name }), "info", "installs", game.id);
      } catch (error) {
        toast(t("Couldn't move {name}: {error}", { name: game.name, error: errorText(error) }), "warn", "installs", game.id);
      } finally {
        transfer.finish();
      }
    }
  } finally {
    stop();
  }
}
