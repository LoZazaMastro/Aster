import type { Game } from "./types";

type Entry = Pick<Game, "id" | "name" | "installed" | "installedAt" | "hidden" | "kind" | "emulationPlatform">;
const playable = (game: Entry) => game.installed && !game.hidden && game.kind !== "app" && !game.emulationPlatform;
/** An installation recorded this recently is a new one, also when its game was never listed before. */
const RECENT_S = 24 * 60 * 60;
/** More unknown games than this at once are an account or a folder just linked, not installations. */
const APPEARED = 3;

/** The games installed between two readings of the library, whoever installed them: Aster, the store's own
 *  program, or either of them while Aster was closed. */
export function justInstalled(before: readonly Entry[], after: readonly Entry[], nowS: number) {
  if (before === after || !before.length) return [];
  const known = new Map(before.map((game) => [game.id, game]));
  const recorded = (game: Entry) => !!game.installedAt && nowS - game.installedAt < RECENT_S;
  const appeared = after.filter((game) => playable(game) && !known.has(game.id));
  return after.filter((game) => {
    if (!playable(game)) return false;
    const was = known.get(game.id);
    if (!was) return recorded(game) || appeared.length <= APPEARED;
    // The Store's copy of a game is recorded a moment after it is first listed.
    return !was.installed || recorded(game) && was.installedAt !== game.installedAt;
  }).map((game) => game.id);
}
