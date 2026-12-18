import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AsterLoader } from "../components/AsterLoader";
import { Cover } from "../components/Cover";
import { SectionRibbon } from "../components/SectionRibbon";
import { ShelfRail } from "../components/ShelfRail";
import { useHints, type Hint } from "../components/Hints";
import { useGridColumns, useHandler, useScrollFocus, useWindow } from "../hooks";
import { t } from "../i18n";
import { useScreenEntry } from "../motion";
import { Layer, useInput } from "../input";
import { openGameDetails, openGameMenu, setFocus, setSelected, useStore } from "../store";
import type { Game, StorePage } from "../types";

/** A list too long to have here, fetched as the player gets to it. */
export type Pager = (start: number, page: number) => Promise<StorePage>;

export interface Shelf {
  id: string;
  title: string;
  games: Game[];
  /** Where the whole list comes from, when the shelf only has its start. */
  pager?: Pager;
  /** A way on from this shelf, as a tile after its games. */
  action?: { label: string; text: string; run: () => void };
}

/** A filter: shelves of picks, or a grid of games. */
export interface Mode {
  id: string;
  label: string;
  shelves?: Shelf[];
  games?: Game[];
  pager?: Pager;
}

/** Covers on a shelf; a tile past them opens the whole list. */
const SHELF_SHOWN = 12;

type Tile = { kind: "game"; game: Game } | { kind: "all" } | { kind: "action" };

/** Each game once: two store entries can stand for the same game the player has. */
export function uniqueGames(games: Game[]): Game[] {
  const seen = new Set<string>();
  return games.filter((g) => !seen.has(g.id) && !!seen.add(g.id));
}

function tilesOf(shelf: Shelf): Tile[] {
  const tiles: Tile[] = uniqueGames(shelf.games).slice(0, SHELF_SHOWN).map((game) => ({ kind: "game", game }));
  if (shelf.pager || shelf.games.length > SHELF_SHOWN) tiles.push({ kind: "all" });
  if (shelf.action) tiles.push({ kind: "action" });
  return tiles;
}

/** Pages of a list, kept per list so that coming back to it doesn't start over. */
function usePages(key: string, pager: Pager | undefined, active: boolean) {
  const pages = useRef(new Map<string, { games: Game[]; loaded: number; more: boolean; busy: boolean; failed: boolean }>());
  const [, redraw] = useState(0);
  const load = useCallback(() => {
    if (!pager) return;
    const page = pages.current.get(key) ?? { games: [], loaded: 0, more: true, busy: false, failed: false };
    pages.current.set(key, page);
    if (page.busy || !page.more) return;
    page.busy = true;
    page.failed = false;
    redraw((n) => n + 1);
    pager(page.games.length, page.loaded)
      .then((next) => {
        const seen = new Set(page.games.map((g) => g.id));
        const fresh = next.games.filter((g) => !seen.has(g.id));
        page.games = [...page.games, ...fresh];
        page.loaded += 1;
        // A page with nothing new would ask for the same page again.
        page.more = next.more && fresh.length > 0;
      })
      .catch(() => {
        page.failed = true;
        page.more = false;
      })
      .finally(() => {
        page.busy = false;
        redraw((n) => n + 1);
      });
  }, [key, pager]);
  useEffect(() => {
    if (active && pager && !pages.current.has(key)) load();
  }, [active, key, pager, load]);
  // A list that failed (offline, the store not answering) tries again when it is shown again: it used to
  // stay empty or stop growing until Aster restarted.
  useEffect(() => {
    const page = pages.current.get(key);
    if (active && pager && page?.failed && !page.busy) { page.more = true; load(); }
  }, [active, key]); // eslint-disable-line react-hooks/exhaustive-deps
  const page = pages.current.get(key);
  return { games: page?.games ?? [], more: page?.more ?? false, busy: page?.busy ?? !!pager, failed: page?.failed ?? false, load };
}

function ShelfRow({ shelf, focused, col, runningIds, bottomPassBadge, onPick }: {
  shelf: Shelf; focused: boolean; col: number; runningIds: string[]; bottomPassBadge: boolean; onPick: (n: number, options?: boolean) => void;
}) {
  const showCounts = useStore((s) => s.settings?.aster?.showCollectionCounts !== false);
  const tiles = tilesOf(shelf);
  const pickCover = useHandler((game: Game) => onPick(tiles.findIndex((t) => t.kind === "game" && t.game === game)));
  const pickOptions = useHandler((game: Game) => onPick(tiles.findIndex((t) => t.kind === "game" && t.game === game), true));
  return (
    <section className={`gp-shelf ${focused ? "is-active" : ""}`}>
      <h2 className="gp-shelf-title">
        {t(shelf.title)}
        {showCounts && !shelf.pager && <span className="gp-shelf-count">{shelf.games.length}</span>}
      </h2>
      <ShelfRail focusKey={`${focused}:${col}`}>
        {tiles.map((tile, n) =>
          tile.kind === "game" ? (
            <Cover key={tile.game.id} game={tile.game} focused={focused && n === col} running={runningIds.includes(tile.game.id)} lazy installMark={false} storeMark={false} storeArtwork bottomPassBadge={bottomPassBadge} onClick={pickCover} onOptions={pickOptions} />
          ) : (
            <div key={tile.kind} className={`cover library-card store-tile ${focused && n === col ? "is-focused" : ""}`} data-ui-click="" onClick={() => onPick(n)}>
              <div className="cover-frame">
                {tile.kind === "all" ? (
                  <div className="library-card-inner">
                    <svg viewBox="0 0 24 24">
                      <rect x="3" y="3" width="7.5" height="7.5" rx="2" />
                      <rect x="13.5" y="3" width="7.5" height="7.5" rx="2" />
                      <rect x="3" y="13.5" width="7.5" height="7.5" rx="2" />
                      <rect x="13.5" y="13.5" width="7.5" height="7.5" rx="2" />
                    </svg>
                    {showCounts && !shelf.pager && <span className="library-card-count">{shelf.games.length}</span>}
                    <span className="library-card-label">{t("See all")}</span>
                  </div>
                ) : (
                  <div className="library-card-inner store-tile-action">
                    <span className="store-tile-text">{shelf.action!.text}</span>
                    <span className="library-card-label">{shelf.action!.label}</span>
                  </div>
                )}
              </div>
            </div>
          ),
        )}
      </ShelfRail>
    </section>
  );
}

/**
 * A store: picks on shelves that open into full lists, then everything and each genre as grids.
 * What the player already has lives in the library; here games that are installed play and the
 * rest open their page.
 */
export function Browse({ active, label, modes, own, xbox = false, emptyText }: {
  active: boolean; label: string; modes: Mode[]; own?: (game: Game) => Game; xbox?: boolean; emptyText?: string;
}) {
  const running = useStore((s) => s.running);
  const runningIds = useMemo(() => running.map((r) => r.id), [running]);
  const [modeId, setModeId] = useState<string>();
  const m = Math.max(0, modes.findIndex((mode) => mode.id === modeId));
  const mode = modes[m];
  /** A shelf opened into its full list. */
  const [openedShelf, setOpened] = useState<Shelf | null>(null);
  // Read again from the current shelves: a game installed or a catalogue refreshed meanwhile showed old data.
  const opened = openedShelf ? mode.shelves?.find((shelf) => shelf.id === openedShelf.id) ?? openedShelf : null;

  const listing = opened ?? (mode.shelves ? null : mode);
  const shelvesKey = mode.id;
  const listKey = `${shelvesKey}:${opened?.id ?? ""}`;
  const screenRef = useScreenEntry<HTMLElement>(listKey);
  const pages = usePages(listKey, listing?.pager, active);
  const fromPages = useMemo(() => (listing?.pager ? uniqueGames(own ? pages.games.map(own) : pages.games) : null), [listing, pages.games, own]);
  const grid = listing ? fromPages ?? listing.games ?? [] : null;

  // Shelves: which one, and the place on each.
  const shelves = mode.shelves ?? [];
  const [rowOf, setRowOf] = useState<Record<string, number>>({});
  const [cols, setCols] = useState<Record<string, number>>({});
  const r = Math.min(rowOf[shelvesKey] ?? 0, Math.max(0, shelves.length - 1));
  const shelf = shelves[r] as Shelf | undefined;
  const colKey = (s: Shelf) => `${mode.id}:${s.id}`;
  const tiles = shelf ? tilesOf(shelf) : [];
  const c = shelf ? Math.min(cols[colKey(shelf)] ?? 0, Math.max(0, tiles.length - 1)) : 0;
  const tile = grid ? undefined : tiles[c];
  // Grids: one index.
  const [index, setIndex] = useState(0);
  const i = Math.min(index, Math.max(0, (grid?.length ?? 1) - 1));

  const game = grid ? grid[i] : tile?.kind === "game" ? tile.game : undefined;
  const shelvesBox = useRef<HTMLDivElement>(null);
  const gridBox = useRef<HTMLDivElement>(null);
  const gridEl = useRef<HTMLDivElement>(null);
  const end = useRef<HTMLDivElement>(null);
  const gridCols = useGridColumns(gridEl, `${listKey}:${grid?.length ? 1 : 0}`);
  const shown = useWindow(grid?.length ?? 0, i, gridCols, listKey, end);
  useScrollFocus(shelvesBox, `${shelvesKey}:${r}`);
  useScrollFocus(gridBox, `${listKey}:${i}`);

  useEffect(() => {
    if (!active) return;
    setSelected(game?.id ?? null);
    if (game) setFocus(game);
  }, [active, game]);

  // The next page comes as the player nears the end of what's here.
  const nearEnd = !!listing?.pager && !!grid && shown >= grid.length - gridCols * 2;
  useEffect(() => {
    if (active && nearEnd && pages.more && !pages.busy) pages.load();
  }, [active, nearEnd, pages.more, pages.busy, pages.load]);

  const toMode = (n: number) => {
    const next = modes[n];
    if (!next) return;
    setModeId(next.id);
    setOpened(null);
    setIndex(0);
  };
  const switchMode = (d: number) => {
    const next = m + d;
    if (next < 0 || next >= modes.length) return "edge" as const;
    toMode(next);
  };
  const setCol = (n: number) => shelf && setCols((s) => ({ ...s, [colKey(shelf)]: n }));
  const open = openGameDetails;
  const openShelf = (s: Shelf) => {
    setOpened(s);
    setIndex(0);
  };
  const activate = (s: Shelf, kind: Tile["kind"]) => (kind === "all" ? openShelf(s) : s.action?.run());
  const optionsInGrid = useHandler((g: Game) => {
    const index = grid?.indexOf(g) ?? -1;
    if (index < 0) return;
    setIndex(index);
    openGameMenu(g);
  });
  const pickInGrid = useHandler((g: Game) => {
    const n = grid?.indexOf(g) ?? -1;
    if (n === i) open(g);
    else if (n >= 0) setIndex(n);
  });

  useInput(
    (a) => {
      switch (a) {
        case "lb":
          return switchMode(-1);
        case "rb":
          return switchMode(1);
        case "b":
          if (!opened) return false;
          setOpened(null);
          return;
        case "a":
          if (tile && tile.kind !== "game" && shelf) return activate(shelf, tile.kind);
          if (!game) return "edge";
          return open(game);
        case "menu":
          return game ? openGameMenu(game) : "edge";
      }
      if (grid) {
        switch (a) {
          case "left":
            return i % gridCols === 0 ? "edge" : setIndex(i - 1);
          case "right":
            return i % gridCols === gridCols - 1 || i >= grid.length - 1 ? "edge" : setIndex(i + 1);
          case "up":
            return i < gridCols ? "edge" : setIndex(i - gridCols);
          case "down":
            return Math.floor(i / gridCols) >= Math.floor((grid.length - 1) / gridCols) ? "edge" : setIndex(Math.min(i + gridCols, grid.length - 1));
          default:
            return false;
        }
      }
      switch (a) {
        case "left":
          return c > 0 ? setCol(c - 1) : "edge";
        case "right":
          return c < tiles.length - 1 ? setCol(c + 1) : "edge";
        case "up":
          return r > 0 ? setRowOf((s) => ({ ...s, [shelvesKey]: r - 1 })) : "edge";
        case "down":
          return r < shelves.length - 1 ? setRowOf((s) => ({ ...s, [shelvesKey]: r + 1 })) : "edge";
        default:
          return false;
      }
    },
    Layer.view,
    active,
  );

  const hints: Hint[] = [];
  if (game) hints.push(["a", "Details"]);
  else if (tile) hints.push(["a", "Select"]);
  if (modes.length > 1) hints.push([["lb", "rb"], "Filter"]);
  if (opened) hints.push(["b", "Back"]);
  hints.push(["y", "Search"]);
  useHints(hints, Layer.view, active);

  const showCounts = useStore((s) => s.settings?.aster?.showCollectionCounts !== false);
  return (
    <main ref={screenRef} aria-label={label} className={`library gamepass store-browse${xbox ? " xbox-browse" : ""}`}>
      {opened && <div className="library-head">
        <div className="filter-rail">
          <h1 className="filter is-active library-browse-heading">{t(opened.title)}
            {showCounts && !listing?.pager && <span className="filter-count">{grid?.length ?? 0}</span>}
          </h1>
        </div>
      </div>}
      {modes.length > 1 && <SectionRibbon active={active} preserveSpace={false} showAll
        items={modes.map((item, index) => ({ id: item.id, label: t(item.label), count: showCounts && index === m && !listing?.pager ? item.games?.length : undefined }))}
        value={mode.id} label={t("Filter")} onSelect={(id) => toMode(modes.findIndex((item) => item.id === id))} />}

      {mode.shelves && (
        <div className={`gp-shelves ${opened ? "is-covered" : ""}`} ref={shelvesBox}>
          {shelves.map((s, n) => (
            <ShelfRow
              key={s.id}
              shelf={s}
              focused={n === r}
              col={n === r ? c : cols[colKey(s)] ?? 0}
              runningIds={runningIds}
              bottomPassBadge={xbox}
              onPick={(k, options) => {
                const picked = tilesOf(s)[k];
                if (!options && n === r && k === c) return picked.kind === "game" ? open(picked.game) : activate(s, picked.kind);
                setRowOf((st) => ({ ...st, [shelvesKey]: n }));
                setCols((st) => ({ ...st, [colKey(s)]: k }));
                if (options && picked?.kind === "game") openGameMenu(picked.game);
              }}
            />
          ))}
        </div>
      )}
      {grid &&
        (grid.length ? (
          <div className="grid-scroll" ref={gridBox} key={listKey}>
            <div className="grid" ref={gridEl}>
              {grid.slice(0, shown).map((g, n) => (
                <Cover key={g.id} game={g} focused={n === i} running={running.some((r) => r.id === g.id)} lazy installMark={false} storeMark={false} storeArtwork bottomPassBadge={xbox} onClick={pickInGrid} onOptions={optionsInGrid} />
              ))}
            </div>
            <div ref={end} />
          </div>
        ) : (
          <div className="grid-empty" key="empty">
            {pages.busy ? <AsterLoader variant="block" delay={200} /> : pages.failed ? t("Couldn't reach the store") : emptyText ?? t("Nothing here yet")}
          </div>
        ))}

      {game && (
        <div className="library-focus" key={game.id}>
          <span className="library-focus-name">{game.name}</span>
          <span className="library-focus-meta">
            {game.genres?.[0]}
            {game.price && (
              <>
                {game.genres?.[0] && <span className="meta-dot" />}
                {t(game.price)}
              </>
            )}
            {game.installed && (
              <>
                {(game.genres?.[0] || game.price) && <span className="meta-dot" />}
                {t("Installed")}
              </>
            )}
          </span>
        </div>
      )}
    </main>
  );
}
