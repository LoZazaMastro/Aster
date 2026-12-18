import type { Game } from "./types";

/** Why a game is proposed tonight. Each reason is a different way of looking at the library,
 *  so the picks never come from one list and never from chance alone. */
export type TonightReason = "resume" | "leaving" | "almost" | "complete" | "unfinished" | "fresh" | "trending" | "released"
  | "favorite" | "genre" | "backlog" | "classic";
export type TonightPick = { game: Game; reason: TonightReason; genre?: string };

const DAY = 86_400;
/** The game being played always comes first; the other reasons take turns behind it (see tonightPicks). */
const ORDER: TonightReason[] = ["resume", "leaving", "almost", "complete", "unfinished", "fresh", "trending", "released", "favorite", "genre", "backlog", "classic"];
/** From this share of the achievements on, the story is taken as told: what is left is the extras.
 *  Aster has no record of the credits rolling; the achievements are the nearest thing it can read. */
const STORY_DONE = 40;
/** From here on it is a matter of a few evenings. */
const NEARLY_ALL = 75;

const daysSince = (stamp: number | null | undefined, now: number) =>
  stamp && Number.isFinite(stamp) && stamp > 0 && stamp <= now ? (now - stamp) / DAY : Infinity;

const played = (game: Game) => Number.isFinite(game.playtimeMinutes) ? game.playtimeMinutes : 0;
const genreKey = (name: string) => name.normalize("NFKC").trim().replace(/\s+/gu, " ").toLowerCase();

/** More recently played games count first. A capped share of lifetime minutes breaks ties,
 *  since the library does not record how much of that time fell in the last 60 days. */
export function mostPlayedGenre(games: Game[], now: number) {
  const counts = new Map<string, { key: string; label: string; games: number; time: number }>();
  for (const game of games) {
    if (daysSince(game.lastPlayed, now) > 60 || played(game) < 30) continue;
    const genres = new Map((game.genres ?? []).map((name) => [genreKey(name), name.trim()]));
    genres.delete("");
    for (const [key, label] of genres) {
      const current = counts.get(key) ?? { key, label, games: 0, time: 0 };
      current.games += 1 / genres.size;
      current.time += Math.min(played(game), 600) / genres.size;
      counts.set(key, current);
    }
  }
  const best = [...counts.values()].sort((a, b) => b.games - a.games || b.time - a.time || a.key.localeCompare(b.key))[0];
  return best && { key: best.key, label: best.label };
}

/** Days since a release date written "2025-11-04", "2025-11" or "2025"; Infinity when unknown or still to come. */
function daysOut(date: string | null | undefined, now: number) {
  const parts = date?.match(/^(\d{4})(?:-(\d{2}))?(?:-(\d{2}))?/);
  // A bare year says too little to call a game new.
  if (!parts?.[2]) return Infinity;
  return daysSince(Date.UTC(Number(parts[1]), Number(parts[2]) - 1, Number(parts[3] ?? 1)) / 1000, now);
}

/** Candidates for one reason, best first. `turn` moves along each list, so asking again brings other games. */
function candidates(reason: TonightReason, games: Game[], now: number, trending: ReadonlySet<string>, genre?: string): Game[] {
  const idle = (game: Game) => daysSince(game.lastPlayed, now);
  const percent = (game: Game) => game.achievements?.percent ?? 0;
  const arrived = (game: Game) => daysSince(game.installedAt ?? game.addedAt, now);
  const by = (score: (game: Game) => number) => (a: Game, b: Game) => score(b) - score(a) || a.name.localeCompare(b.name);
  // Suggestions are games to start now: only the trending reason looks past what is installed.
  const here = games.filter((game) => game.installed);
  switch (reason) {
    // In the middle of it: played these two weeks, more than a first look, and the story not yet told.
    case "resume": return here.filter((game) => idle(game) <= 14 && played(game) >= 30 && percent(game) < STORY_DONE).sort(by((game) => -idle(game)));
    // On its way out of Game Pass: now or never.
    case "leaving": return here.filter((game) => game.tags?.includes("leaving")).sort(by(played));
    // Most of the achievements are there: a few evenings from all of them.
    case "almost": return here.filter((game) => percent(game) >= NEARLY_ALL && percent(game) < 100).sort(by(percent));
    // The story is behind, the extras are not: collectibles, side quests, the last achievements.
    case "complete": return here.filter((game) => percent(game) >= STORY_DONE && percent(game) < NEARLY_ALL && played(game) >= 120)
      .sort(by((game) => -idle(game)));
    // Started in earnest, then left for weeks.
    case "unfinished": return here.filter((game) => played(game) >= 60 && idle(game) > 21 && idle(game) <= 240 && percent(game) < STORY_DONE)
      .sort(by((game) => played(game) / Math.max(30, idle(game))));
    // Arrived this month and never opened.
    case "fresh": return here.filter((game) => played(game) === 0 && arrived(game) <= 30).sort(by((game) => -arrived(game)));
    // What many are playing right now, and this library has: the ones on this PC first. Not the game already in hand.
    case "trending": return games.filter((game) => (trending.has(game.id) || game.tags?.includes("popular")) && idle(game) > 14)
      .sort(by((game) => (game.installed ? 1e9 : 0) + played(game)));
    // Out these three months and barely touched.
    case "released": return here.filter((game) => daysOut(game.releaseDate, now) <= 90 && played(game) < 120 && idle(game) > 14)
      .sort(by((game) => (game.installed ? 1e6 : 0) - daysOut(game.releaseDate, now)));
    // Marked as a favourite, untouched for a month.
    case "favorite": return here.filter((game) => game.favorite && idle(game) > 30).sort(by(played));
    case "genre": return genre ? here.filter((game) => idle(game) > 14 && game.genres?.some((name) => genreKey(name) === genre))
      .sort(by((game) => (game.installed ? 1e6 : 0) + (played(game) === 0 ? 1e5 : 0))) : [];
    // Owned for more than a month and never started: the ones on this PC first, the biggest before the others.
    case "backlog": return here.filter((game) => played(game) === 0 && !game.lastPlayed && arrived(game) > 30)
      .sort(by((game) => (game.installed ? 1e15 : 0) + (game.sizeBytes ?? 0)));
    // The ones played most of all, not seen for half a year.
    case "classic": return here.filter((game) => played(game) >= 600 && idle(game) > 180).sort(by(played));
  }
}

/** Up to `count` games, each for its own reason while reasons last, then second choices in the same order.
 *  A game appears once, under the first reason that claims it. `trending` holds the ids of the library's
 *  games that the stores list among the most played or sold right now. */
export function tonightPicks(games: Game[], now: number, turn = 0, count = 9, trending: ReadonlySet<string> = new Set(), genre = mostPlayedGenre(games, now)): TonightPick[] {
  const found = ORDER.map((reason) => ({ reason, games: candidates(reason, games, now, trending, genre?.key) })).filter((list) => list.games.length > 0);
  // More reasons than places: the game in hand keeps the first, the others take turns, so a reason is not
  // left out every day only because it comes late in the list.
  const first = found.filter((list) => list.reason === "resume");
  const rest = found.filter((list) => list.reason !== "resume");
  const shift = rest.length > count - first.length ? turn % rest.length : 0;
  const lists = [...first, ...rest.slice(shift), ...rest.slice(0, shift)];
  const picks: TonightPick[] = [];
  const taken = new Set<string>();
  const total = lists.reduce((sum, list) => sum + list.games.length, 0);
  for (let round = 0; picks.length < count && round < total; round++) {
    let added = false;
    for (const list of lists) {
      if (picks.length >= count) break;
      // Each list starts `turn` places in, and wraps: another turn, another face of the same library.
      for (let step = 0; step < list.games.length; step++) {
        const game = list.games[(turn + round + step) % list.games.length];
        if (taken.has(game.id)) continue;
        taken.add(game.id);
        picks.push(list.reason === "genre" && genre ? { game, reason: list.reason, genre: genre.label } : { game, reason: list.reason });
        added = true;
        break;
      }
    }
    if (!added) break;
  }
  return picks;
}
