import { useEffect, useMemo, useState } from "react";
import { patchAster } from "../aster";
import { api } from "../api";
import { errorText, locale } from "../i18n";
import { toast, useStore } from "../store";
import type { Game } from "../types";
import { compareSortNames, gameNameOrder, gameSortName, placeBySortName } from "../gameOrder";
import { cleanTitle, sagaCompare, sagaPlaces, type GameSeries, type SagaGame, type SagaPlace } from "../sagaOrder";

/**
 * How each Library collection is sorted and which of its games it shows. Kept per collection
 * (a Steam page sorted by playtime doesn't change Installed games) in Aster's settings, so a
 * backup carries it: only what differs from the collection's usual view is saved.
 *
 * Andrea, 10 Dec (E79): X opens a pop-up with «Sort by» (a dropdown), «Installed first» (a switch),
 * then «Show»: installed, not installed, favorites only; then Reset. In Emulation there is no size,
 * no installed first and no installed / not installed: every emulated game is on this PC.
 */
export const librarySorts = ["az", "za", "newest", "oldest", "played", "playtime", "added", "size", "smallest"] as const;
export type LibrarySort = typeof librarySorts[number];
export const libraryShows = ["installed", "uninstalled", "favorites"] as const;
export type LibraryShow = typeof libraryShows[number];
export type LibraryView = { sort: LibrarySort; first: boolean; show: Record<LibraryShow, boolean> };
/** `sort: "installed"` was the first version's «Installed first» sort: now A–Z with the switch on. */
export type StoredLibraryView = { sort?: LibrarySort | "installed"; first?: boolean; show?: Partial<Record<string, boolean>> };

declare module "../types" {
  interface AsterSettings {
    libraryViews?: Record<string, StoredLibraryView>;
  }
}

/** Where the first version kept the views, on this PC only: moved into the settings once. */
const legacyKey = "aster.library.views";
const showDefaults: Record<LibraryShow, boolean> = { installed: true, uninstalled: true, favorites: false };
/** Collections whose games are all installed (or all not), so installed/not installed mean nothing there. */
const singleState = new Set(["installed", "fav", "uninstalled"]);

const empty: Record<string, StoredLibraryView> = {};
export const useLibraryViews = () => useStore((state) => state.settings?.aster?.libraryViews ?? empty);

function save(next: Record<string, StoredLibraryView>) {
  void patchAster({ libraryViews: next }).catch((error) => toast(errorText(error), "warn"));
}

/** Views saved on this PC by the first version go into the settings, once, without replacing newer ones. */
export function migrateLibraryViews() {
  let legacy: unknown;
  try { legacy = JSON.parse(localStorage.getItem(legacyKey) ?? "null"); } catch { legacy = null; }
  if (!legacy || typeof legacy !== "object" || Array.isArray(legacy) || !useStore.getState().settings) return;
  const current = useStore.getState().settings?.aster?.libraryViews ?? {};
  const next = { ...(legacy as Record<string, StoredLibraryView>), ...current };
  if (Object.keys(next).length !== Object.keys(current).length) save(next);
  try { localStorage.removeItem(legacyKey); } catch { /* storage unavailable */ }
}

/** What a collection offers in the pop-up: decided by the games it holds before any filter. */
export type LibraryViewOptions = { sorts: LibrarySort[]; shows: LibraryShow[]; first: boolean; defaultFirst: boolean; defaultSort: LibrarySort };

export function libraryViewOptions(id: string, games: readonly Game[], storeOrder: boolean): LibraryViewOptions {
  const emulation = id.startsWith("emulation:");
  const mixed = !emulation && !singleState.has(id);
  const sorts = librarySorts.filter((sort) =>
    sort === "size" || sort === "smallest" ? !emulation && games.some((game) => game.sizeBytes != null)
      : sort === "added" ? games.some((game) => (game.addedAt ?? game.installedAt) != null)
        : sort === "newest" || sort === "oldest" ? games.some((game) => releaseKey(game) != null)
          : true);
  const shows = libraryShows.filter((show) =>
    show === "installed" || show === "uninstalled" ? mixed : id !== "fav" && id !== "emulation:fav");
  return { sorts, shows, first: mixed, defaultFirst: storeOrder && mixed, defaultSort: "az" };
}

export function libraryView(options: LibraryViewOptions, stored?: StoredLibraryView): LibraryView {
  const old = stored?.sort === "installed";
  const asked = old ? undefined : stored?.sort as LibrarySort | undefined;
  const sort = asked && options.sorts.includes(asked) ? asked : options.defaultSort;
  const first = options.first && (typeof stored?.first === "boolean" ? stored.first : old || options.defaultFirst);
  const show = { ...showDefaults };
  for (const key of options.shows) if (typeof stored?.show?.[key] === "boolean") show[key] = stored.show[key]!;
  return { sort, first, show };
}

/** How many choices differ from the collection's usual view: the sort and the switch count as one each. */
export function libraryViewChanges(view: LibraryView, options: LibraryViewOptions) {
  return (view.sort === options.defaultSort ? 0 : 1) + (options.first && view.first !== options.defaultFirst ? 1 : 0)
    + options.shows.filter((key) => view.show[key] !== showDefaults[key]).length;
}

const savedViews = () => useStore.getState().settings?.aster?.libraryViews ?? {};

export function setLibraryView(id: string, patch: StoredLibraryView) {
  const all = savedViews();
  const current = all[id] ?? {};
  save({ ...all, [id]: { ...current, ...patch, show: { ...current.show, ...patch.show } } });
}

export function resetLibraryView(id: string) {
  const { [id]: _, ...rest } = savedViews();
  save(rest);
}

/** "2025-11-04", "2025-11" or "2025" as a number that sorts by date; nothing for an unknown one. */
export function releaseKey(game: Game, found?: ReadonlyMap<string, number>): number | null {
  const [, year, month, day] = /^(\d{4})(?:-(\d{2}))?(?:-(\d{2}))?/.exec(game.releaseDate ?? "") ?? [];
  return year ? Number(year) * 10000 + Number(month ?? 0) * 100 + Number(day ?? 0) : found?.get(game.id) ?? null;
}

/** A console game run by an emulator (the Library's own rule, E9). Andrea, 10 Dec (E79): its size on disk
 *  is never shown, neither in its details nor on Home, and the Emulation tab doesn't sort by it. */
export const isEmulatedGame = (game: Game) => !!game.emulationPlatform || (game.source === "custom" && game.sourceId.startsWith("emu-"));

/** The saga of each game that has one (sagaOrder.ts): IGDB's collections first, the title for the rest. */
const sagaGame = (game: Game, found?: ReadonlyMap<string, number>): SagaGame => ({ id: game.id, name: game.name, release: releaseKey(game, found) });
export function sagas(games: readonly Game[], series?: ReadonlyMap<string, GameSeries>, found?: ReadonlyMap<string, number>) {
  return sagaPlaces(games.map((game) => sagaGame(game, found)), (game) => series?.get(cleanTitle(game.name)));
}

/**
 * The release dates of saga games Aster doesn't have yet, asked once per game from the details the
 * game page uses (Steam, Store), only for games that belong to a saga. Emulated games carry the year
 * of their catalog entry already.
 */
const asked = new Set<string>();
const foundDates = new Map<string, number>();
// The answers outlive a restart: the same games were asked again at every start, with every catalog behind each.
const SAGA_DATES = "aster.sagaDates";
const DAY = 86_400_000;
const answers: Record<string, [year: number, at: number]> = (() => {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(SAGA_DATES) ?? "{}");
    return Object.fromEntries(Object.entries(saved && typeof saved === "object" ? saved as Record<string, [number, number]> : {})
      .filter(([, answer]) => Array.isArray(answer) && Date.now() - answer[1] < (answer[0] ? 90 : 14) * DAY));
  } catch { return {}; }
})();
for (const [id, [year]] of Object.entries(answers)) {
  asked.add(id);
  if (year) foundDates.set(id, year * 10000);
}
const keepAnswer = (id: string, year: number) => {
  answers[id] = [year, Date.now()];
  try { localStorage.setItem(SAGA_DATES, JSON.stringify(answers)); } catch { /* asked again next time */ }
};
export function useSagaReleaseDates(games: readonly Game[], series?: ReadonlyMap<string, GameSeries>): ReadonlyMap<string, number> {
  const [version, setVersion] = useState(0);
  const wanted = useMemo(() => {
    const saga = sagas(games, series);
    // Only the ones IGDB gave no first release for.
    return games.filter((game) => saga.has(game.id) && saga.get(game.id)!.release === null && !game.releaseDate && !asked.has(game.id)
      && game.source !== "custom").slice(0, 40).map((game) => game.id);
  }, [games, series]);
  useEffect(() => {
    if (!wanted.length) return;
    let live = true;
    void (async () => {
      for (const id of wanted) {
        if (!live) return;
        if (asked.has(id)) continue;
        asked.add(id);
        try {
          const details = await api.getDetails(id);
          const year = /\b(19[5-9]\d|20\d\d)\b/.exec(details?.releaseDate ?? "")?.[1];
          if (year) foundDates.set(id, Number(year) * 10000);
          if (details) keepAnswer(id, Number(year ?? 0));
        } catch { /* no details: the game keeps its place by name */ }
      }
      if (live) setVersion((n) => n + 1);
    })();
    return () => { live = false; };
  }, [wanted]);
  return useMemo(() => new Map(foundDates), [version]); // eslint-disable-line react-hooks/exhaustive-deps
}

/** The collection's games as the view asks. */
export function applyLibraryView(games: Game[], view: LibraryView, options: LibraryViewOptions, dates?: ReadonlyMap<string, number>,
  series?: ReadonlyMap<string, GameSeries>): Game[] {
  const on = (key: LibraryShow) => !options.shows.includes(key) || view.show[key] === showDefaults[key] ? null : view.show[key];
  const installed = on("installed"), uninstalled = on("uninstalled"), favorites = on("favorites");
  const shown = installed === null && uninstalled === null && favorites === null ? games
    : games.filter((game) => (installed !== false || !game.installed) && (uninstalled !== false || game.installed)
      && (!favorites || game.favorite));
  const language = locale();
  // «Sort as» (game properties) stands in for the title, as in Steam (gameOrder.ts).
  const name = gameNameOrder(language);
  const release = (game: Game) => releaseKey(game, dates);
  // Games without the value (never played, unknown size or release date) go after the others, by name.
  const ordered = (value: (game: Game) => number | null | undefined, direction: 1 | -1) => (a: Game, b: Game) => {
    const x = value(a), y = value(b);
    if (x == null || y == null) return x == null && y == null ? name(a, b) : x == null ? 1 : -1;
    return direction * (x - y) || name(a, b);
  };
  const descending = (value: (game: Game) => number | null | undefined) => ordered(value, -1);
  // A–Z keeps each saga together in the order it came out. A game the player gave a «Sort as» stays out of
  // the sagas and goes right after the game its sort name follows (placeBySortName): named
  // «LEGO® The Lord of the Rings™ 2», LEGO® The Hobbit™ comes right after LEGO® The Lord of the Rings™.
  const named = view.sort === "az" ? shown.filter((game) => game.sortAs?.trim()) : [];
  const bySaga = named.length ? shown.filter((game) => !game.sortAs?.trim()) : shown;
  const saga = view.sort === "az" ? sagas(bySaga, series, dates) : new Map<string, SagaPlace>();
  const byRelease = ordered(release, 1);
  const inSaga = sagaCompare(saga, (a, b) => compareSortNames(a.name, b.name, language));
  const titles = (a: Game, b: Game) => {
    const x = saga.get(a.id)?.saga, y = saga.get(b.id)?.saga;
    if (x && x === y) return inSaga(sagaGame(a, dates), sagaGame(b, dates));
    return compareSortNames(x ?? gameSortName(a), y ?? gameSortName(b), language) || name(a, b);
  };
  const compare: Record<LibrarySort, (a: Game, b: Game) => number> = {
    az: titles,
    za: (a, b) => name(b, a),
    newest: descending(release),
    oldest: byRelease,
    played: descending((game) => game.lastPlayed || null),
    playtime: descending((game) => game.playtimeMinutes || null),
    added: descending((game) => game.addedAt ?? game.installedAt),
    size: descending((game) => game.sizeBytes),
    smallest: ordered((game) => game.sizeBytes, 1),
  };
  const sort = compare[view.sort];
  if (view.sort === "az" && named.length) {
    const alphabetical = (games: Game[], chosen: Game[]) => placeBySortName([...games].sort(sort), chosen, language);
    if (!view.first) return alphabetical(bySaga, named);
    return [true, false].flatMap((installed) => alphabetical(bySaga.filter((game) => game.installed === installed),
      named.filter((game) => game.installed === installed)));
  }
  return [...shown].sort(view.first ? (a, b) => Number(b.installed) - Number(a.installed) || sort(a, b) : sort);
}
