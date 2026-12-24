import { HOME_PIN_LIMIT } from "./aster";
import { compareGames } from "./gameOrder";
import { gamePassGames, isGame } from "./store";
import type { Game, Running, Settings } from "./types";

const SHELF_SIZE = 20;

/** The live dot includes the configurator. The store appends newer launches last,
 * so a tie at the same second should favor the last one, too. */
export function newestLaunches(running: Running[]): readonly Running[] {
  return running.length < 2 ? running : [...running].reverse().sort((a, b) => b.startedAt - a.startedAt);
}

/** Imported games share a discovery date. Only a session or a confirmed install is recent activity. */
export function shelf(games: Game[], running: Running[], installing: Set<string>, catalog: Game[], pins?: string[], sources?: Settings["sources"], addedPins?: Record<string, number>, storeGames: Record<string, Game> = {}, removed: Record<string, number> = {}): Game[] {
  const now = Date.now() / 1000;
  const valid = (date?: number | null) => date && date > 0 && date <= now ? date : 0;
  const sessions = new Map(running.filter(session => session.detected).map(session => [session.id, valid(session.startedAt)]));
  // «Remove from Home» (issue #15): the game stays off the row until it is played or installed again.
  const taken = (id: string, played: number, installed: number) => {
    const at = removed[id];
    return typeof at === "number" && at > 0 && at / 1000 >= Math.max(played, installed);
  };
  const ranked = games.filter(game => game.installed && !game.hidden && isGame(game)).map(game => ({
    game,
    played: Math.max(valid(game.lastPlayed), sessions.get(game.id) ?? 0),
    installed: valid(game.installedAt),
  })).filter(item => !taken(item.game.id, item.played, item.installed));
  ranked.sort((a,b) =>
    Math.max(b.played, b.installed) - Math.max(a.played, a.installed)
    || b.played - a.played
    || Number(b.game.playtimeMinutes > 0) - Number(a.game.playtimeMinutes > 0)
    || Number(b.game.favorite) - Number(a.game.favorite)
    || valid(b.game.addedAt) - valid(a.game.addedAt)
    || compareGames(a.game, b.game) || a.game.id.localeCompare(b.game.id));
  const installedXbox = new Set(games.filter(game => game.source === "xbox" && game.installed)
    .map(game => game.sourceId.toLowerCase()));
  const activeStore = [...installing].flatMap(id => {
    const entry = storeGames[id];
    return entry?.id.startsWith("msstore:") && !installedXbox.has(entry.sourceId.toLowerCase()) ? [entry] : [];
  });
  const onItsWay = [
    ...gamePassGames(games, catalog.filter(game => installing.has(game.id))),
    ...games.filter(game => installing.has(game.id)),
    ...activeStore,
  ].filter(game => !game.installed && !game.hidden && isGame(game));
  const slots = new Map<string,Game>();
  for (const game of [...onItsWay, ...ranked.map(item => item.game)]) {
    if (!slots.has(game.id)) slots.set(game.id,game);
  }
  // Reserve live slots before applying the ordinary shelf limit and pin dates.
  // Pending launches stay out of play history even when they take the first slot.
  const enabled = (game: Game) => game.source === "custom" || sources?.[game.source] !== false;
  const live: Game[] = [];
  for (const { id } of newestLaunches(running)) {
    const game = slots.get(id);
    if (game && enabled(game)) {
      live.push(game);
      slots.delete(id);
    }
  }
  const eligible = [...slots.values()].filter(enabled);
  const pinned = new Set((pins ?? []).slice(0, HOME_PIN_LIMIT));
  const free = Math.max(0, SHELF_SIZE - live.length - eligible.filter(game => pinned.has(game.id)).length);
  const recent = new Set(eligible.filter(game => !pinned.has(game.id)).slice(0, free).map(game => game.id));
  const visible = eligible.filter(game => pinned.has(game.id) || recent.has(game.id));
  if (!addedPins || !pinned.size) return live.concat(visible);
  // Downloads already in progress keep their existing leading slot among ordinary games.
  const latestActivity = ranked.length ? Math.max(ranked[0].played, ranked[0].installed) : 0;
  const activity = new Map(ranked.map(({game,played,installed}) => [game.id, Math.max(played,installed)]));
  const rank = (game:Game) => Math.max(activity.get(game.id) ?? latestActivity,
    pinned.has(game.id) ? valid((addedPins[game.id] ?? 0) / 1000) : 0);
  return live.concat(visible.sort((a,b) => rank(b)-rank(a)));
}


