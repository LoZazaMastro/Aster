import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { useScreenEntry } from "../motion";
import { AsterSearching } from "./AsterSearching";
import { useHandler, useScrollFocus } from "../hooks";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { gamePassGames, isCatalog, isGame, isStoreItem, launch, onGamePass, openGameDetails, openGameMenu, ownCopy, searchStores, setFocus, useStore } from "../store";
import type { XboxOwnership } from "../api";
import type { Game } from "../types";
import { matches } from "../util";
import { Cover } from "./Cover";
import { AsterSearchField } from "./AsterSearchField";
import { useHints } from "./Hints";
import { InlineKeyboard } from "./InlineKeyboard";

// Resolve the action for this copy, never by title across stores. Library games are
// owned unless the account says otherwise. Membership only covers the current catalog.
function resultAction(game: Game, access: boolean | null | undefined, ownership: XboxOwnership | undefined, gamePass: boolean) {
  if (game.installed || !isGame(game)) return "ready";
  if (access != null) return access ? "download" : "buy";
  if (ownership === "owned") return "download";
  if (isStoreItem(game)) return "buy";
  if (isCatalog(game) || ownership === "pass" || ownership === "none") {
    return gamePass && (isCatalog(game) || onGamePass(game)) ? "download" : "buy";
  }
  return "download";
}

export function Search() {
  const open = useStore((s) => s.overlay === "search");
  const games = useStore((s) => s.games);
  const catalog = useStore((s) => s.catalog);
  const running = useStore((s) => s.running);
  const access = useStore((s) => s.access);
  const xboxOwned = useStore((s) => s.xboxOwned);
  const gamePass = useStore((s) => !!s.settings?.gamePass);
  const [query, setQuery] = useState("");
  const [zone, setZone] = useState<"keys" | "results">("keys");
  const [index, setIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const surface = useScreenEntry<HTMLDivElement>(open ? "search" : null);
  const rail = useRef<HTMLDivElement>(null);

  // The stores answer after what's already here, once typing pauses.
  const [hits, setHits] = useState<Game[]>([]);
  const [searching, setSearching] = useState(false);
  // The store answers stay with their words: coming back from a result's page (which closes the search)
  // found them wiped, with the focus on an empty row and «A Open» doing nothing.
  const hitsFor = useRef("");
  useEffect(() => {
    const text = query.trim();
    if (!open) return;
    if (text.length < 2) { hitsFor.current = ""; setHits([]); setSearching(false); return; }
    if (hitsFor.current === text) return;
    setSearching(true);
    let live = true;
    const timer = setTimeout(() => {
      void searchStores(text).then((found) => {
        if (!live) return;
        hitsFor.current = text;
        setHits(found);
        setSearching(false);
      });
    }, 350);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [query, open]);

  const results = useMemo(() => {
    if (!query.trim()) return [];
    const own = games.filter((g) => !g.hidden && matches(g, query));
    const listed = gamePassGames(games, catalog);
    const pass = listed.filter((g) => isCatalog(g) && matches(g, query));
    const seen = new Set([...own, ...pass].map((g) => g.id));
    // Keep a duplicate's square art when the library copy has only a poster.
    const squares = new Map<string, string[]>();
    for (const g of listed) if (g.art.squareCover?.length) squares.set(g.id, g.art.squareCover);
    const stores = hits.map((hit) => {
      const copy = hit.source === "xbox" ? ownCopy(hit) : games.find(g => g.id === hit.id) ?? hit;
      if (hit.art.squareCover?.length && !squares.has(copy.id)) squares.set(copy.id, hit.art.squareCover);
      return copy;
    }).filter((g) => !g.hidden && !seen.has(g.id) && seen.add(g.id));
    return [...own, ...pass, ...stores].slice(0, 36).map(g => {
      const squareCover = squares.get(g.id);
      return squareCover && !g.art.squareCover?.length ? { ...g, art: { ...g.art, squareCover } } : g;
    });
  }, [games, catalog, query, hits]);
  const i = Math.min(index, Math.max(0, results.length - 1));
  useScrollFocus(rail, `${zone}${i}`, { axis: "x", align: "center" });

  useLayoutEffect(() => {
    if (!open) return;
    if (useStore.getState().resumeSearch) {
      useStore.setState({ resumeSearch: false });
    } else {
      setQuery("");
      setZone("keys");
      setIndex(0);
    }
  }, [open]);

  useEffect(() => {
    if (zone === "results" && results[i]) setFocus(results[i]);
  }, [zone, i, results]);

  // A new query starts at the left. Late store results, Start and Enter
  // all belong to the same query and must preserve the horizontal position.
  useLayoutEffect(() => {
    rail.current?.scrollTo({ left: 0, behavior: "instant" });
    setIndex(0);
  }, [query]);
  const close = () => useStore.setState({ overlay: null });
  const goToResults = () => {
    if (!results.length) return false;
    input.current?.blur();
    setZone("results");
    return true;
  };

  useInput(
    (a) => {
      if (a === "b" || a === "search") return close();
      const g = results[i];
      switch (a) {
        case "left":
          if (i === 0) return "edge";
          return setIndex(i - 1);
        case "right":
          if (i >= results.length - 1) return "edge";
          return setIndex(i + 1);
        case "down":
          return setZone("keys");
        case "up":
          return "edge";
        case "a":
          if (!g) return "silent";
          if (isGame(g)) return openGameDetails(g);
          close();
          void launch(g);
          return "silent";
        case "menu":
          return g && isGame(g) ? openGameMenu(g) : "edge";
        default:
          return "silent";
      }
    },
    Layer.overlay,
    open && zone === "results",
  );
  useHints(
    results[i] && isGame(results[i])
        ? [["a","Details"], ["menu","Game options"], ["b","Close"]]
        : [["a", "Open app"], ["b", "Close"]],
    Layer.overlay,
    open && zone === "results",
  );
  // No results to stand on: the keyboard comes back instead of an empty row whose «A» did nothing.
  useEffect(() => { if (open && zone === "results" && !results.length) setZone("keys"); }, [open, zone, results.length]);

  // Stable handlers keep memo(Cover) working while the results scroll.
  const resultOptions = useHandler((g: Game) => {
    setZone("results");
    setIndex(results.findIndex((item) => item.id === g.id));
    openGameMenu(g);
  });
  const resultClick = useHandler((g: Game) => {
    if (isGame(g)) return openGameDetails(g);
    close();
    void launch(g);
  });
  // The overlay fades out as it closes: never a cut back to the screen below.
  return (
    <AnimatePresence>{open && <motion.div key="search" className="search aster-search-keyboard" ref={surface} role="dialog" aria-modal="true" aria-label={t("Search")}
      exit={{ opacity: 0 }} transition={{ duration: .2, ease: [.4, 0, 1, 1] }}>
      <AsterSearchField className="aster-global-search-field" ref={input} value={query} maxLength={40}
        focused={zone === "keys"} aria-label={t("Search games")} placeholder={t("Search games")}
        onChange={(event) => { setQuery(event.target.value); setZone("keys"); }}
        onFocus={() => setZone("keys")} submit={goToResults} submitLabel={t("Search")} />
      <div className={`search-results ${zone === "results" ? "is-active" : ""}`}>
        {results.length === 0 ? (
          query.trim() && (searching
            ? <div className="search-empty"><AsterSearching caption={t("Searching the stores…")} /></div>
            : <div className="search-empty">{t("No matches")}</div>)
        ) : (
          <div className="search-rail" ref={rail}
            onWheel={event => {
              const row = event.currentTarget;
              // Horizontal gestures and Shift+wheel already scroll natively.
              if (event.ctrlKey || event.shiftKey || Math.abs(event.deltaX) >= Math.abs(event.deltaY)
                || row.scrollWidth <= row.clientWidth + 1) return;
              const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? row.clientWidth : 1;
              row.scrollLeft += event.deltaY * unit;
            }}
            onScroll={event => {
              // Switching back to a controller should start on a visible tile.
              if (!document.documentElement.hasAttribute("data-pointer-navigation")) return;
              const row = event.currentTarget;
              const first = row.children[0] as HTMLElement | undefined;
              const next = row.children[1] as HTMLElement | undefined;
              if (!first || !next) return;
              const stride = next.offsetLeft - first.offsetLeft;
              if (stride <= 0) return;
              const last = results.length - 1;
              const center = (row.scrollLeft + row.clientWidth / 2 - (first.offsetParent === row ? first.offsetLeft : first.offsetLeft - row.offsetLeft) - first.offsetWidth / 2) / stride;
              setIndex(row.scrollLeft <= 1 ? 0 : row.scrollLeft + row.clientWidth >= row.scrollWidth - 1
                ? last : Math.max(0, Math.min(last, Math.round(center))));
            }}>
            {results.map((g, n) => (
              <Cover
                key={g.id}
                game={g}
                focused={zone === "results" && n === i}
                running={running.some((r) => r.id === g.id)}
                searchResult={resultAction(g, access[g.id], xboxOwned[g.id], gamePass)}
                showName={zone === "results" && n === i}
                onOptions={isGame(g) ? resultOptions : undefined}
                onClick={resultClick}
              />
            ))}
          </div>
        )}
      </div>
      {zone === "keys" && <InlineKeyboard search field={input} value={query} maxLength={40} onChange={setQuery}
        inputPriority={Layer.overlay + 1} onConfirm={() => { goToResults(); }} onExitUp={goToResults}
        restoreOnCancel={false} onCancel={close} allowPointer={surface} />}
    </motion.div>}</AnimatePresence>
  );
}
