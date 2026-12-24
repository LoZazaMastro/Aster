import { useShelfFocus } from "../useShelfFocus";
import { useShallow } from "zustand/react/shallow";
import { AnimatePresence, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { prefetchGogCovers } from "../gogCover";
import { FirstVisitGuide, useFirstVisit, type GuideStep } from "../components/FirstVisitGuide";
import { matchesRule } from "../aster";
import type { CustomTab } from "../types";
import { SectionRibbon } from "../components/SectionRibbon";
import { Cover, coverPath, coverPreloadSrc } from "../components/Cover";
import { artEdge, cancelPreloads, measuredTileEdge, preloadCapacity, preloadImages, prepareThumbnails, Priority } from "../artLoader";
import { gameBusy, scheduleWhenGameIdle, waitForGameIdle } from "../gameIdle";
import { GlyphText, SourceIcon } from "../components/Glyph";
import { ShortcutGlyph } from "../components/ShortcutGlyph";
import { libraryIcons } from "../components/libraryIcons";
import { AsterState } from "../design";
import { useHints, type Hint } from "../components/Hints";
import { scrollGridTarget, scrollGridTo, useHandler } from "../hooks";
import { locale, t } from "../i18n";
import { isFastNavigation, Layer, navigationScrollBehavior, useInput } from "../input";
import { useScreenEntry } from "../motion";
import { gamePassGames, isGame, isPassTitle, openGameDetails, openGameMenu, openSignIn, setFocus, setSelected, useStore } from "../store";
import type { Game, Source } from "../types";
import { SOURCE_NAME } from "../util";
import { useJustifiedRows, useLibraryRows } from "./libraryRows";
import { consoleAspect, hasWideBoxes, PORTRAIT_ASPECT, useEmulationCoverAspects } from "../emulationCovers";
import { uniqueGames } from "./Browse";
import { GamePassMark } from "../components/GamePassMark";
import { EmulationConsoleMark, emulationConsoleName, emulationConsoleOrder, hasExtendedConsoleLogo } from "../components/EmulationConsoleMark";
import { LibraryViewPanel } from "../components/LibraryViewPanel";
import { applyLibraryView, libraryView, libraryViewChanges, libraryViewOptions, migrateLibraryViews, useLibraryViews, useSagaReleaseDates, type LibraryView, type LibraryViewOptions } from "./libraryView";
import "./library-rows.css";
import { useGameSeries } from "../gameSeries";
import { gameNameOrder } from "../gameOrder";

/** A store whose games the library only shows in full after signing in. */
type Account = "steam" | "xbox";

interface Filter {
  id: string;
  label: string;
  source?: Source;
  /** The Xbox Game Pass collection: its own logo, beside the Xbox one. */
  pass?: boolean;
  /** A console's collection on the Emulation tab: its own mark. */
  console?: string;
  games: Game[];
  /** Stores to sign in to, as tiles after the games. */
  signIn: Account[];
  /** How the player sorted and filtered it (X), and what it offers for that. */
  view?: { value: LibraryView; options: LibraryViewOptions; changes: number; key: string };
}

type Tile = { kind: "game"; game: Game } | { kind: "sign-in"; store: Account };

/** The Library's rows in artLoader's queue: dropped and kept apart from the Home's backgrounds. */
const libraryPreloads = "library";
let warmPending = false;

/**
 * Before the Library is opened (it is mounted on the first visit), the covers of its first screen
 * are made and decoded in the background, so that visit shows them at once. Called by the Home a few
 * seconds after start; does nothing until the grid has been measured once, on any earlier run.
 */
export function warmLibraryCovers() {
  if (warmPending) return;
  if (gameBusy()) {
    warmPending = true;
    void waitForGameIdle().then(() => {
      warmPending = false;
      warmLibraryCovers(); // Read the latest games, filters and tile size after the last game.
    });
    return;
  }
  const edge = artEdge.tile();
  const { games, settings } = useStore.getState();
  if (!edge || !games.length) return;
  const square = settings?.aster?.gameCoverShape === "square";
  const installed = games.filter((game) => !game.hidden && isGame(game) && game.installed
    && !(game.source === "custom" && (game.sourceId.startsWith("emu-") || !!game.emulationPlatform)));
  const options = libraryViewOptions("installed", installed, false);
  const first = applyLibraryView(installed, libraryView(options, settings?.aster?.libraryViews?.installed), options).slice(0, warmTiles);
  prepareThumbnails(first.map((game) => ({ path: coverPath(game, square) ?? "", edge })), "library-first");
  preloadImages(first.map((game) => coverPreloadSrc(game, square, edge)), Priority.preload, libraryPreloads);
}
/** Seven columns by the nine rows a 16:9 screen mounts (useLibraryRows: the rows in view and two either side). */
const warmTiles = 63;

/**
 * Everything the player has, from every store: what's installed first, then picks, what's on
 * the accounts and not installed, and each store on its own. The store tabs only sell.
 */
export function Library({ active, custom, emulation = false }: { active: boolean; custom?: CustomTab; emulation?: boolean }) {
  const games = useStore((s) => s.games);
  const running = useStore((s) => s.running);
  const runningIds = useMemo(() => new Set(running.map(({ id }) => id)), [running]);
  const pcSquare = useStore((s) => s.settings?.aster?.gameCoverShape === "square");
  // Andrea (173, 9 Dec evening): emulated games follow the cover shape chosen for the PC games — squares
  // with squares; with vertical covers, each console's original box at the same height.
  const emulationSquare = pcSquare;
  const square = emulation ? emulationSquare : pcSquare;
  const original = emulation && !emulationSquare;
  const aspects = useEmulationCoverAspects(emulation);
  const language = useStore((s) => s.settings?.language);
  const reduced = useReducedMotion();
  // Progress ticks update Cover directly. Only membership or a replacement
  // of the catalog entry should rebuild the collections.
  const installing = useStore(useShallow((state) => Object.keys(state.installs)));
  const storeGames = useStore((state) => state.storeGames);
  const sources = useStore((s) => s.settings?.sources);
  const showCounts = useStore((s) => s.settings?.aster?.showCollectionCounts !== false);
  const steamIn = useStore((s) => !!s.accounts?.steam.connected);
  const xboxIn = useStore((s) => !!s.accounts?.xboxGamertag);
  const catalog = useStore((s) => s.catalog);
  const xboxOwned = useStore((s) => s.xboxOwned);
  const gamePass = useStore((s) => !!s.settings?.gamePass && !!s.settings?.sources.xbox);
  // Andrea (E9): emulated games live in the Emulation tab only, never among the PC games («Installed»,
  // «Local games»). Custom collections still see every game.
  const visible = useMemo(() => games.filter((g) => !g.hidden && isGame(g)
    && (emulation || !!custom || !(g.source === "custom" && (g.sourceId.startsWith("emu-") || !!g.emulationPlatform)))), [games, emulation, custom]);
  const installed = useMemo(() => visible.filter((g) => g.installed), [visible]);

  const collections = useMemo(() => {
    if (custom) {
      const found = visible.filter((game) => !custom.rules.length || (custom.match === "any"
        ? custom.rules.some((rule) => matchesRule(game, rule))
        : custom.rules.every((rule) => matchesRule(game, rule))));
      return [{ id: custom.id, label: custom.name, games: found, signIn: [] }] satisfies Filter[];
    }
    const name = gameNameOrder(locale());
    if (emulation) {
      // The Emulation tab: every console game, the favourites, then one collection per console
      // in the order of the consoles' own list.
      const emulated = visible.filter((game) => !!game.emulationPlatform).sort(name);
      const list: Filter[] = [{ id: "emulation:all", label: "All games", games: emulated, signIn: [] }];
      const favorites = emulated.filter((game) => game.favorite);
      if (favorites.length) list.push({ id: "emulation:fav", label: "Favorites", games: favorites, signIn: [] });
      const found = new Set(emulated.map((game) => game.emulationPlatform as string));
      for (const id of [...emulationConsoleOrder.filter((id) => found.has(id)), ...[...found].filter((id) => !emulationConsoleOrder.includes(id)).sort()]) {
        list.push({ id: "emulation:" + id, label: emulationConsoleName(id), console: id,
          games: emulated.filter((game) => game.emulationPlatform === id), signIn: [] });
      }
      return list;
    }
    // Show in-flight installs in the grid without marking them playable.
    const pending = new Map<string, Game>();
    const existing = new Set(installed.map(game => game.id));
    const xboxPackages = new Set(installed.filter(game => game.source === "xbox" && game.sourceId)
      .map(game => game.sourceId.toLowerCase()));
    for (const id of installing) {
      const game = games.find((g) => g.id === id) ?? catalog.find((g) => g.id === id) ?? storeGames[id];
      if (!game || existing.has(id) || game.hidden || !isGame(game) || game.emulationPlatform || (game.source === "custom" && game.sourceId.startsWith("emu-"))) continue;
      const pkg = game.source === "xbox" && game.sourceId.toLowerCase();
      if (pkg && xboxPackages.has(pkg)) continue;
      if (pkg) xboxPackages.add(pkg);
      pending.set(id, game);
    }
    const missing = visible.filter((g) => !g.installed).sort(name);
    const signedOut: Account[] = [...(sources?.steam && !steamIn ? (["steam"] as const) : []), ...(sources?.xbox && !xboxIn ? (["xbox"] as const) : [])];
    const stores = new Set<Source>([...visible.map((g) => g.source), ...signedOut]);
    const list: Filter[] = [
      { id: "installed", label: "Installed (collection)", games: [...pending.values(), ...installed], signIn: [] },
      { id: "fav", label: "Favorites", games: installed.filter((x) => x.favorite), signIn: [] },
    ];
    // Without a sign-in the account's games simply aren't there: no sign-in tiles among them.
    const downloadable = missing.filter(game => !pending.has(game.id));
    if (downloadable.length) list.push({ id: "uninstalled", label: "Downloadable", games: downloadable, signIn: [] });
    // One store would only show the whole library again.
    // Xbox holds what the player bought; Game Pass titles they haven't bought are a collection of
    // their own, right after it, while they say they subscribe: installed first, then the PC catalog.
    const pass = gamePass ? uniqueGames(gamePassGames(visible, catalog)).filter((g) => !g.hidden && isPassTitle(g)) : [];
    // Without Game Pass, what the Store says came only through it (or left the account) isn't the player's.
    const passIds = new Set(gamePass ? pass.map((g) => g.id)
      : visible.filter((g) => g.source === "xbox" && (xboxOwned[g.id] === "pass" || xboxOwned[g.id] === "none")).map((g) => g.id));
    if (gamePass) stores.add("xbox");
    if (stores.size > 1 || pass.length)
      for (const s of Object.keys(SOURCE_NAME) as Source[]) {
        if (!stores.has(s)) continue;
        const own = installed.filter((g) => g.source === s && !passIds.has(g.id));
        const rest = missing.filter((g) => g.source === s && !passIds.has(g.id));
        list.push({ id: s, label: SOURCE_NAME[s], source: s, games: [...own, ...rest], signIn: signedOut.filter((a) => a === s) });
        if (s === "xbox" && gamePass) list.push({ id: "gamepass", label: "Xbox Game Pass", source: "xbox", pass: true,
          games: [...pass.filter((g) => g.installed), ...pass.filter((g) => !g.installed).sort(name)], signIn: [] });
      }
    // Collections with no games aren't shown (no favourites, nothing recent…); the
    // store tabs stay, with their count of 0. With nothing at all, the installed tab stays as the empty state.
    const shown = list.filter((entry) => entry.source || entry.games.length > 0 || entry.signIn.length > 0);
    return shown.length ? shown : list.slice(0, 1);
  }, [games, visible, installed, installing, storeGames, sources, steamIn, xboxIn, custom, emulation, language, catalog, xboxOwned, gamePass]);

  // Each collection sorted and filtered as the player chose with X; its count follows what it shows.
  const views = useLibraryViews();
  const settingsLoaded = useStore((s) => !!s.settings);
  useEffect(() => { if (settingsLoaded) migrateLibraryViews(); }, [settingsLoaded]);
  // E78: the release dates of saga games still unknown, so a saga follows the order it came out in.
  // Andrea, 11 Dec: IGDB's collections and first releases decide the sagas (sagaOrder.ts, game_series.rs).
  const series = useGameSeries(visible);
  const sagaDates = useSagaReleaseDates(visible, series);
  const filters = useMemo(() => collections.map((entry): Filter => {
    const options = libraryViewOptions(entry.id, entry.games, !!entry.source);
    const value = libraryView(options, views[entry.id]);
    const changes = libraryViewChanges(value, options);
    return { ...entry, games: applyLibraryView(entry.games, value, options, sagaDates, series),
      view: { value, options, changes, key: changes ? JSON.stringify(value) : "" } };
  }), [collections, views, language, sagaDates, series]);
  const [viewPanel, setViewPanel] = useState(false);

  // The chosen collection is kept by id, so one appearing or disappearing (a download that
  // starts or ends) doesn't move the library to another collection.
  const [filterChoice, setFilterChoice] = useState<{ index: number; id?: string }>({ index: 0 });
  const setFilterIndex = (index: number) => setFilterChoice({ index, id: filters[index]?.id });
  // First visit: Aster shows the installed games, then moves the library to the ones still to download.
  const guide = useFirstVisit("library");
  const [selection, setSelection] = useState<{ index: number; id?: string }>({ index: 0 });
  const [dir, setDir] = useState<"l" | "r" | "u" | "d">("r");
  const chosen = filterChoice.id ? filters.findIndex((entry) => entry.id === filterChoice.id) : -1;
  // When the chosen collection goes away (the last download ends, the last favourite is removed) the
  // library stays next to where it was, on the collection before it, and that becomes the choice.
  const f = chosen >= 0 ? chosen : Math.max(0, Math.min(filterChoice.id ? filterChoice.index - 1 : filterChoice.index, filters.length - 1));
  useLayoutEffect(() => {
    if (filterChoice.id && chosen < 0 && filters[f]) setFilterChoice({ index: f, id: filters[f].id });
  }, [chosen, f, filterChoice.id, filters]);
  const filter = filters[f];
  // A new sort or filter enters like another collection: the grid fades in again from the top.
  const page = filter.id + (filter.view?.key ? ":" + filter.view.key : "");
  const guideShown = active && !custom && !emulation && !guide.complete;
  const shelfFocus = useShelfFocus(active && !viewPanel && !guideShown);
  const filterPage = useScreenEntry<HTMLDivElement>(page);
  // …and from its first game, as when the collection is chosen.
  const viewKey = filter.view?.key;
  const previousView = useRef({ id: filter.id, key: viewKey });
  useLayoutEffect(() => {
    const previous = previousView.current;
    previousView.current = { id: filter.id, key: viewKey };
    if (previous.id === filter.id && previous.key !== viewKey) setSelection({ index: 0 });
  }, [filter.id, viewKey]);
  useEffect(() => { if (!active) setViewPanel(false); }, [active]);
  // The sign-in comes first: after the last game nobody found it, and the store looked like it only had installed games.
  const tiles = useMemo<Tile[]>(() => [...filter.signIn.map((store) => ({ kind: "sign-in" as const, store })), ...filter.games.map((game) => ({ kind: "game" as const, game }))], [filter]);
  // Andrea, 14 Dec: the vertical covers of the GOG games not installed are looked up for the whole shelf.
  useEffect(() => { if (active) prefetchGogCovers(filter.games); }, [active, filter.games]);
  const anchoredIndex = selection.id ? tiles.findIndex((x) => x.kind === "game" && x.game.id === selection.id) : -1;
  const i = anchoredIndex >= 0 ? anchoredIndex : Math.min(selection.index, Math.max(0, tiles.length - 1));
  const setIndex = (index: number) => {
    const next = tiles[index] as Tile | undefined;
    setSelection({ index, id: next?.kind === "game" ? next.game.id : undefined });
  };
  const tile = tiles[i] as Tile | undefined;
  const game = tile?.kind === "game" ? tile.game : undefined;

  // Rows as tall as the collection's tallest box: one console's own shape, or, where consoles mix, each
  // box keeps its shape and they stand on the same line.
  const rowAspect = useMemo(() => {
    if (square) return 1;
    if (!original) return PORTRAIT_ASPECT;
    const consoles = filter.console ? [filter.console] : [...new Set(filter.games.map((game) => game.emulationPlatform))];
    return consoles.length ? Math.min(...consoles.map((id) => consoleAspect(aspects, id))) : PORTRAIT_ASPECT;
  }, [square, original, filter, aspects]);
  // Boxes of several consoles together (all games, favourites): rows as wide as the library, the boxes
  // of each row one height (Andrea, 9 Dec), instead of columns that leave wide boxes adrift.
  const tileAspects = useMemo(() => original && !filter.console
    ? tiles.map((x) => x.kind === "game" ? consoleAspect(aspects, x.game.emulationPlatform) : PORTRAIT_ASPECT) : null,
  [original, filter.console, tiles, aspects]);
  const columnsLayout = useLibraryRows(tiles.length, i, page, rowAspect, active && !tileAspects, !!reduced);
  const justified = useJustifiedRows(tileAspects, i, page, active, !!reduced);
  const { grid, scroller, range, position, onScroll } = tileAspects ? justified : columnsLayout;
  const { start, end } = tileAspects ? justified : columnsLayout;
  const tileHeight = tileAspects ? justified.target : columnsLayout.tileHeight;
  // For the preloads: about one row's worth of boxes.
  const cols = tileAspects ? Math.max(1, justified.rows[0] ? justified.rows[0].end - justified.rows[0].start : 1) : columnsLayout.columns;
  // Covers are asked at the size this grid shows them, not at the Home's: measured here, remembered
  // for the next start (artLoader.ts). Until it is known (the very first visit, before the grid is
  // measured) no cover is mounted, so none is asked for at a size that would be thrown away at once.
  // The long edge: a box lying on its side is wider than tall; a justified row may be a little taller.
  const widest = tileAspects ? Math.max(1, ...tileAspects) * 1.3 : Math.max(1, rowAspect);
  const tileEdge = measuredTileEdge(Math.max(tileHeight * (tileAspects ? 1.3 : 1), tileHeight * widest), emulation ? "emulation" : "library");
  // Mounted ahead of its first visit (hidden, so useLibraryRows hasn't measured it) on a PC where
  // the size isn't remembered yet: the grid's columns are enough to know it.
  const [, measuredHidden] = useState(false);
  useEffect(() => {
    if (tileEdge || !grid.current) return;
    const width = Number.parseFloat(getComputedStyle(grid.current).gridTemplateColumns);
    if (width > 0 && measuredTileEdge(width * Math.max(1, 1 / rowAspect), emulation ? "emulation" : "library")) measuredHidden(true);
  });
  // The rows just outside the painted window, decoded before they scroll in: more of them ahead in
  // the direction of travel, and more again while a direction is held.
  // In the time between two frames: with hundreds of games the list alone takes longer than one frame has.
  useEffect(() => {
    if (!active || !cols || !tileEdge) return;
    const task = requestIdleCallback(() => {
    const ahead = (isFastNavigation() ? 10 : 4) * cols;
    const up = dir === "u";
    const before = tiles.slice(Math.max(0, start - (up ? ahead : cols * 2)), start);
    const after = tiles.slice(end, end + (up ? cols * 2 : ahead));
    const nearest = [...after.slice(0, cols), ...before.slice(-cols).reverse()];
    const rest = up ? [...before.slice(0, -cols).reverse(), ...after.slice(cols)] : [...after.slice(cols), ...before.slice(0, -cols).reverse()];
    const src = (tile: Tile) => tile.kind === "game" ? coverPreloadSrc(tile.game, square, tileEdge) : "";
    const near = nearest.map(src).filter(Boolean);
    const far = rest.map(src).filter(Boolean);
    // Then the rest of the collection, as far as artLoader keeps them, while nothing else is loading:
    // a direction held down outruns any row-by-row preload (seven covers every 60 ms), so after a
    // moment on the page the rows it will fly over are decoded already.
    const room = Math.max(0, preloadCapacity(tileEdge) - (end - start) - nearest.length - rest.length);
    const beyondAfter = tiles.slice(end + after.length);
    const beyondBefore = tiles.slice(0, Math.max(0, start - before.length)).reverse();
    const beyond = (up ? [...beyondBefore, ...beyondAfter] : [...beyondAfter, ...beyondBefore]).slice(0, room).map(src).filter(Boolean);
    // Rows passed over in a long jump aren't worth decoding any more.
    cancelPreloads(new Set([...near, ...far, ...beyond]), Priority.now, libraryPreloads);
    // Among equals artLoader starts with the one asked for last: the farthest are asked first.
    preloadImages(beyond.reverse(), Priority.preload, libraryPreloads);
    preloadImages(far.reverse(), Priority.preload, libraryPreloads);
    preloadImages(near, Priority.near, libraryPreloads);
    }, { timeout: 120 });
    return () => cancelIdleCallback(task);
  }, [active, cols, start, end, tiles, dir, square, tileEdge]);
  // The scaled copies of every cover at this size, made in the background (this collection's first):
  // a row scrolled to for the first time is then a file read, not a picture to decode and scale.
  useEffect(() => {
    if (!active || !tileEdge) return;
    return scheduleWhenGameIdle(600, () => prepareThumbnails([...filter.games, ...visible]
      .map((entry) => ({ path: coverPath(entry, square) ?? "", edge: tileEdge })), emulation ? "emulation" : "library"));
  }, [active, tileEdge, filter.games, visible, square]);

  const scrollToEdge = (bottom: boolean) => {
    const box = scroller.current;
    if (!box) return "edge" as const;
    const target = bottom ? box.scrollHeight - box.clientHeight : 0;
    if (Math.abs(scrollGridTarget(box) - target) < 1) return "edge" as const;
    scrollGridTo(box, target, navigationScrollBehavior(!!reduced));
  };

  useEffect(() => {
    if (!active) return;
    setSelected(game?.id ?? null);
    if (game) setFocus(game);
  }, [active, game]);

  const pick = useHandler((g: Game) => {
    const n = tiles.findIndex((x) => x.kind === "game" && x.game === g);
    if (n >= 0) {
      setIndex(n);
      openGameDetails(g);
    }
  });

  const options = useHandler((g: Game) => {
    const n = tiles.findIndex(tile => tile.kind === "game" && tile.game.id === g.id);
    if (n < 0) return;
    setIndex(n);
    openGameMenu(g);
  });

  const switchFilter = (d: number) => {
    const next = f + d;
    if (next < 0 || next >= filters.length) return "edge" as const;
    setFilterIndex(next);
    setSelection({ index: 0 });
  };

  // Justified rows hold different counts: up and down go to the box nearest below or above the middle.
  const nearestIn = (row: number) => {
    const from = justified.rows[justified.rowOf[i]];
    const to = justified.rows[row];
    if (!from || !to) return -1;
    const k = i - from.start;
    const middle = from.lefts[k] + from.widths[k] / 2;
    let best = to.start;
    to.lefts.forEach((left, n) => {
      const b = best - to.start;
      if (Math.abs(left + to.widths[n] / 2 - middle) < Math.abs(to.lefts[b] + to.widths[b] / 2 - middle)) best = to.start + n;
    });
    return best;
  };
  useInput(
    (a) => {
      if (tileAspects && justified.rows.length && (a === "left" || a === "right" || a === "up" || a === "down")) {
        const r = justified.rowOf[i] ?? 0;
        const row = justified.rows[r];
        if (a === "left") {
          if (i <= row.start) return "edge";
          setDir("l");
          return setIndex(i - 1);
        }
        if (a === "right") {
          if (i >= row.end - 1) return "edge";
          setDir("r");
          return setIndex(i + 1);
        }
        if (a === "up") {
          if (r === 0) return scrollToEdge(false);
          setDir("u");
          return setIndex(nearestIn(r - 1));
        }
        if (r >= justified.rows.length - 1) return scrollToEdge(true);
        setDir("d");
        return setIndex(nearestIn(r + 1));
      }
      switch (a) {
        case "left":
          if (i % cols === 0) return "edge";
          setDir("l");
          return setIndex(i - 1);
        case "right":
          if (i % cols === cols - 1 || i >= tiles.length - 1) return "edge";
          setDir("r");
          return setIndex(i + 1);
        case "up":
          if (i < cols) return scrollToEdge(false);
          setDir("u");
          return setIndex(i - cols);
        case "down": {
          const lastRow = Math.floor((tiles.length - 1) / cols);
          if (Math.floor(i / cols) >= lastRow) return scrollToEdge(true);
          setDir("d");
          return setIndex(Math.min(i + cols, tiles.length - 1));
        }
        case "lb":
          return switchFilter(-1);
        case "rb":
          return switchFilter(1);
        case "a":
          if (tile?.kind === "sign-in") return openSignIn(tile.store);
          if (!game) return "edge";
          setIndex(i);
          return openGameDetails(game);
        case "menu":
          if (!game) return "edge";
          setIndex(i);
          return openGameMenu(game);
        case "x":
          if (!filter.view) return "edge";
          return setViewPanel(true);
        default:
          return false;
      }
    },
    Layer.view,
    active,
  );
  // X opens Sort and filter; while the collection is sorted or filtered, the hint says how many choices are on.
  const changes = filter.view?.changes ?? 0;
  const viewHint: Hint[] = filter.view ? [["x", changes
    ? `${t("Sort and filter")} · ${t(changes === 1 ? "1 active" : "{n} active", { n: changes })}` : "Sort and filter"]] : [];
  // With a single collection LB/RB have nowhere to go, so they aren't offered.
  const tabsHint: Hint[] = filters.length > 1 ? [[["lb", "rb"], "Tabs"]] : [];
  useHints(
    custom
      ? [["a", "Details"], ...viewHint, ["menu", "Game options"], ["y", "Search"]]
      : tile?.kind === "sign-in"
      ? [["a", "Sign in"], ...viewHint, ...tabsHint, ["y", "Search"]]
      : [["a", "Details"], ...viewHint, ["menu", "Game options"], ...tabsHint, ["y", "Search"]],
    Layer.view,
    active,
  );

  const libraryGuide: GuideStep[] = [
    { target: "filter-installed", title: "Your games", text: "Your installed games are here. Pick one to open its game page." },
    ...(filters.some((entry) => entry.id === "uninstalled") ? [{ target: "filter-uninstalled", title: "Downloadable",
      text: "These games are in your store libraries. Pick one to see how to install it." }] : []),
  ];
  // Show the collection each guide step describes.
  const guideStep = libraryGuide[Math.min(guide.index, libraryGuide.length - 1)]?.target;
  useLayoutEffect(() => {
    if (!guideShown || !guideStep) return;
    const target = filters.findIndex((entry) => "filter-" + entry.id === guideStep);
    if (target < 0 || filters[f]?.id === filters[target].id) return;
    setFilterChoice({ index: target, id: filters[target].id });
    setSelection({ index: 0 });
  }, [guideShown, guideStep, filters, f]);
  const header = useMemo(() =>
      <div className="library-head">
        {custom ? <div className="library-custom-title">
          <h1>{custom.name}</h1>
          {showCounts && <span className="filter-count">{t(filter.games.length === 1 ? "1 game" : "{n} games", { n: filter.games.length })}</span>}
        </div> : <SectionRibbon active={active && !viewPanel} preserveSpace={false} showAll label={t("Filter")} value={filter.id}
          items={filters.map((entry) => {
            const icon = libraryIcons[entry.id];
            return {
              id: entry.id, label: t(entry.label), count: showCounts ? entry.games.length : undefined,
              logoOnly: hasExtendedConsoleLogo(entry.console),
              icon: icon ? <ShortcutGlyph className="source-icon" icon={icon} />
                : entry.pass ? <GamePassMark /> : entry.console ? <EmulationConsoleMark consoleId={entry.console} variant={hasExtendedConsoleLogo(entry.console) ? "extended" : "badge"} decorative />
                : entry.source && <SourceIcon source={entry.source} />,
            };
          })}
          onSelect={(id) => {
            setFilterIndex(filters.findIndex((entry) => entry.id === id));
            setSelection({ index: 0 });
          }} />}
      </div>,
    [active, viewPanel, showCounts, custom, f, filter.games.length, filters, language]);

  return (
    <main className="library">
      {guideShown && <FirstVisitGuide steps={libraryGuide} index={Math.min(guide.index, libraryGuide.length - 1)}
        onAdvance={() => {
          if (guide.index >= libraryGuide.length - 1) return guide.finish();
          guide.setIndex(guide.index + 1);
        }}
        onBack={() => {
          if (guide.index === 0) return guide.finish();
          guide.setIndex(guide.index - 1);
        }} />}
      {header}
      <div className="library-viewport" ref={filterPage}>
        <div className="grid-scroll library-windowed-scroll" ref={scroller} onScroll={onScroll}>
          <div className={`library-scroll-range ${range ? "is-measured" : ""}`} style={range}>
            <div className={`grid library-windowed-grid${tileAspects ? " is-justified" : ""}`} ref={grid} key={page} data-dir={dir} style={position}
              data-wide-boxes={(emulation && hasWideBoxes(aspects, filter.console)) || undefined}>
              {(tileEdge ? tiles.slice(start, end) : []).map((x, offset) => {
                const n = start + offset;
                if (x.kind === "game") {
                  const cover = <Cover shelfFocus={shelfFocus} key={x.game.id} game={x.game} focused={n === i} running={runningIds.has(x.game.id)} onClick={pick} onOptions={options} artEdge={tileEdge}
                    storeCoverVisible={active}
                    shape={emulation ? (square ? "square" : "original") : undefined}
                    aspect={original ? consoleAspect(aspects, x.game.emulationPlatform) : undefined} />;
                  return tileAspects ? <div key={x.game.id} className="library-justified-cell" style={justified.cell(n)}>{cover}</div> : cover;
                }
                return (
                  <div key={`sign-in:${x.store}`} className={`cover library-card store-tile ${n === i ? "is-focused" : ""}`} role="button"
                    ref={n === i ? shelfFocus : undefined} tabIndex={n === i ? -1 : undefined}
                    aria-label={[SOURCE_NAME[x.store], t("Sign in to see all your games")].join(", ")}
                    data-ui-click="" onClick={() => (n === i ? openSignIn(x.store) : setIndex(n))}>
                    <div className="cover-frame">
                      <div className="library-card-inner store-tile-action">
                        <SourceIcon source={x.store} />
                        <span className="store-tile-text">{t("Sign in to see all your games")}</span>
                        <span className="library-card-label">{SOURCE_NAME[x.store]}</span>
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
            {tiles.length === 0 && (
              <AsterState kind="empty" compact className="library-grid-empty"
                title={custom || changes ? t("No matching games") : filter.id === "fav"
                  ? <GlyphText text={t("Add a game to favorites from its game options: press {button} on the game.")} button="menu" />
                  : t("Nothing here")} />
            )}
          </div>
        </div>
      </div>
      <AnimatePresence>
        {active && viewPanel && filter.view && <LibraryViewPanel key="library-view" id={filter.id}
          view={filter.view.value} options={filter.view.options} onClose={() => setViewPanel(false)} />}
      </AnimatePresence>
    </main>
  );
}
