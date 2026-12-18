/**
 * Andrea, 11 Dec: which games make a saga in title order, and in what order they go. Before, a saga was only the
 * title before «:» or a number, ordered by a release date most games don't have (the undated ones went last):
 * BioShock 2, Infinite, then BioShock; Watch Dogs: Legion before Watch_Dogs; the LEGO games starting with «The»
 * apart; Vampire Crawlers before Vampire Survivors; Lightning Returns outside Final Fantasy XIII; Sonic everywhere.
 *
 * Now IGDB's collections come first (src-tauri/src/game_series.rs): a game's saga is the largest collection of the
 * library it is in («Final Fantasy», «Sonic the Hedgehog»); a smaller one it is also in («Final Fantasy XIII»,
 * «Sonic Adventure») keeps its games side by side inside the saga. Every LEGO game is one collection. Games IGDB
 * doesn't know join a saga by their title, cleaned of symbols, underscores and a leading «The». Inside a saga the
 * order is the first release (IGDB's, which a remaster shares with its original), then the chapter number.
 */

export interface GameSeries { collections?: string[]; released?: string }
export interface SagaGame { id: string; name: string; /** The library's own date as YYYYMMDD, when it has one. */ release: number | null }
export interface SagaPlace { saga: string; group: string; release: number | null }

/** Andrea: «anche quella sarebbe una collezione, perché sono dei giochi Lego». */
const UMBRELLAS = ["lego"];

/** The title without ™ ® © Ⓡ ⓡ, with spaces for underscores («Watch_Dogs»). Also the key game_series answers by. */
export const cleanTitle = (name: string) => name.replace(/[™®©\u24C7\u24E1\u2117]/g, "").replace(/_/g, " ").replace(/\s+/g, " ").trim();

const words = (name: string) => cleanTitle(name).toLowerCase().replace(/[’`´]/g, "'");
const bare = (name: string) => words(name).replace(/^the\s+/, "");

/** What a sequel shares with its saga: the title before «:» or « - », without a number at the end. */
export function sagaBase(name: string) {
  return bare(name).split(/\s*:\s*|\s+[-–—]\s+/)[0].replace(/\s+(\d+|[ivx]+)$/, "").trim();
}

const ROMAN: Record<string, number> = { i: 1, ii: 2, iii: 3, iv: 4, v: 5, vi: 6, vii: 7, viii: 8, ix: 9, x: 10, xi: 11, xii: 12, xiii: 13, xiv: 14, xv: 15, xvi: 16 };
/** The chapter a title names after its saga («BioShock 2» → 2, «Final Fantasy XIII-2» → 13.2); 1 for the bare name. */
export function chapter(name: string, saga: string) {
  const title = bare(name);
  const rest = title.startsWith(saga) ? title.slice(saga.length) : title;
  if (!rest.trim()) return 1;
  const found = /^\s*(\d{1,2}|[ivx]{1,5})(?:-(\d))?(?=$|[\s:\-–—])/.exec(rest);
  if (!found) return null;
  const main = /^\d/.test(found[1]) ? Number(found[1]) : ROMAN[found[1]];
  return main === undefined ? null : main + (found[2] ? Number(found[2]) / 10 : 0);
}

const day = (text?: string) => {
  const found = /^(\d{4})-(\d{2})-(\d{2})/.exec(text ?? "");
  return found ? Number(found[1]) * 10000 + Number(found[2]) * 100 + Number(found[3]) : null;
};

/** Each game that belongs to a saga, with the saga, its group inside the saga and the date it is ordered by. */
export function sagaPlaces(games: readonly SagaGame[], seriesOf: (game: SagaGame) => GameSeries | undefined): Map<string, SagaPlace> {
  const collections = new Map<string, string[]>();
  const counts = new Map<string, number>();
  for (const game of games) {
    const names = [...new Set((seriesOf(game)?.collections ?? []).map((name) => words(name)).filter(Boolean))];
    collections.set(game.id, names);
    for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
  }
  const shared = (name: string) => (counts.get(name) ?? 0) >= 2;
  const released = (game: SagaGame) => day(seriesOf(game)?.released) ?? game.release;
  const places = new Map<string, SagaPlace>();
  // A game in no smaller collection is a group of its own: only real sub-sagas («Sonic Adventure») stay side by side;
  // the rest of the saga goes by its own dates around them.
  const place = (game: SagaGame, saga: string, group: string) =>
    places.set(game.id, { saga, group: group === saga ? `\u0001${game.id}` : group, release: released(game) });

  for (const game of games) {
    const own = (collections.get(game.id) ?? []).filter(shared)
      .sort((a, b) => (counts.get(b) ?? 0) - (counts.get(a) ?? 0) || a.length - b.length);
    const umbrella = UMBRELLAS.find((brand) => bare(game.name) === brand || bare(game.name).startsWith(brand + " "));
    // The most specific collection it shares with another game holds its group together inside the saga.
    const specific = own.at(-1);
    if (umbrella) place(game, umbrella, specific ?? sagaBase(game.name));
    else if (own.length) place(game, own[0], own.length > 1 ? specific! : own[0]);
  }

  // Games IGDB doesn't know (or put in no shared collection) join a saga their title starts with.
  const sagaNames = [...new Set([...places.values()].map((entry) => entry.saga))].sort((a, b) => b.length - a.length);
  // …or the title of a game IGDB placed («Sonic Adventure DX», which IGDB only knows as «Sonic Adventure», beside
  // «Sonic Adventure 2»), with that game's group.
  const placedBases = games.filter((game) => places.has(game.id))
    .map((game) => ({ base: sagaBase(game.name), place: places.get(game.id)! }))
    .filter((entry) => entry.base.length >= 4).sort((a, b) => b.base.length - a.base.length);
  const rest: SagaGame[] = [];
  for (const game of games) {
    if (places.has(game.id)) continue;
    const base = sagaBase(game.name);
    const joined = sagaNames.find((saga) => base === saga || base.startsWith(saga + " ") || bare(game.name).startsWith(saga + ":"));
    const beside = joined ? undefined : placedBases.find((entry) => base === entry.base || base.startsWith(entry.base + " "));
    if (joined) place(game, joined, base === joined ? joined : base);
    else if (beside) places.set(game.id, { ...beside.place, release: released(game) });
    else rest.push(game);
  }

  // The rest by title alone, as before: the shortest base title that starts the names of at least two games.
  const titles = rest.map((game) => bare(game.name));
  const bases = [...new Set(rest.map((game) => sagaBase(game.name)))].filter((base) => base.length >= 3).sort((a, b) => a.length - b.length);
  const starts = (name: string, base: string) => name === base || name.startsWith(base + " ") || name.startsWith(base + ":");
  for (const base of bases) {
    const members = rest.filter((game, n) => !places.has(game.id) && starts(titles[n], base));
    if (members.length < 2) continue;
    for (const game of members) place(game, base, base);
  }
  return places;
}

/** Order inside one saga: by group (the group's first release), then first release, then chapter, then `byName`. */
export function sagaCompare(places: ReadonlyMap<string, SagaPlace>, byName: (a: SagaGame, b: SagaGame) => number) {
  const groupStart = new Map<string, number | null>();
  for (const entry of places.values()) {
    const key = `${entry.saga}\u0000${entry.group}`;
    const known = groupStart.get(key);
    if (entry.release !== null && (known == null || entry.release < known)) groupStart.set(key, entry.release);
    else if (!groupStart.has(key)) groupStart.set(key, null);
  }
  const later = (x: number | null | undefined, y: number | null | undefined) =>
    x == null || y == null ? (x == null && y == null ? 0 : x == null ? 1 : -1) : x - y;
  return (a: SagaGame, b: SagaGame) => {
    const x = places.get(a.id)!, y = places.get(b.id)!;
    if (x.group !== y.group) {
      const order = later(groupStart.get(`${x.saga}\u0000${x.group}`), groupStart.get(`${y.saga}\u0000${y.group}`));
      if (order) return order;
      return x.group < y.group ? -1 : 1;
    }
    return later(x.release, y.release) || later(chapter(a.name, x.saga), chapter(b.name, y.saga)) || byName(a, b);
  };
}
