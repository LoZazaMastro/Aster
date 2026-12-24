import { useFaceLabels } from "../components/Glyph";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import { AddApp } from "../components/AddGame";
import { AppRemovalConfirmation } from "../components/ActionConfirmation";
import { AppsBackdrop } from "../components/AppsBackdrop";
import { useHints, type Hint } from "../components/Hints";
import { Img } from "../components/Img";
import { TextPrompt } from "../components/TextPrompt";
import { locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { spring, useRem } from "../motion";
import { closeRunning, launch, removeAppFromAster, setFocus, setSelected, useStore } from "../store";
import type { Game } from "../types";
import { compareGames } from "../gameOrder";
import { appStarting, compareAppsByUse } from "../appOrder";
import { AsterLoader } from "../components/AsterLoader";

type Tile = { kind: "add" } | { kind: "app"; app: Game };

/** Tile geometry in rem; mirrors `.apps-shelf .app-tile` in CSS. Like Home's square covers, the
    tile in focus stands first and grows by 9 %, and the shelf slides under it (request 98). */
const TILE_W = 11.52;
const GAP = 1.5;
const FOCUS_SCALE = 1.09;

const PLUS = (
  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round">
    <path d="M12 5v14M5 12h14" />
  </svg>
);
function AppTile({ app, focused, nearby, running, starting, armed, closing, onClick, onOptions }: {
  app: Game; focused: boolean; nearby: boolean; running: boolean; starting: boolean; armed: boolean; closing: boolean; onClick: () => void; onOptions: () => void;
}) {
  const faceLabel = useFaceLabels();
  return (
    <button type="button" data-ui-context="" className={`app-tile ${focused ? "is-focused" : ""}`} onClick={onClick}
      onContextMenu={(event) => { event.preventDefault(); onOptions(); }}
      aria-label={app.name} title={app.name} tabIndex={focused ? 0 : -1}>
      <span className="app-tile-frame" style={{ "--tile": app.color ?? undefined } as React.CSSProperties}>
        {/* Andrea, 18 Dec: an app's artwork is a square cover, which fills its tile; until one is chosen the
            icon Aster reads from the program stays, as before. */}
        {app.art.squareCover?.length
          ? <Img srcs={[...app.art.squareCover]} className="app-tile-cover" lazy={!nearby} showLoading
              fallback={<Img srcs={app.art.icon} className="app-tile-icon" trim fallback={<span className="app-tile-letter">{app.name.slice(0, 1)}</span>} />} />
          : <Img srcs={app.art.icon} className="app-tile-icon" lazy={!nearby} trim showLoading fallback={<span className="app-tile-letter">{app.name.slice(0, 1)}</span>} />}
        {/* Open, as a dock marks it: a dot, no clock. */}
        {/* Andrea, 21 Dec: an app on its way up shows it on its cover, until its program is there or the
            opening fails; the dot of an open app follows. */}
        {starting && !closing && <span className="app-tile-starting" aria-hidden="true"><AsterLoader decorative size="2.2rem" delay={0} /></span>}
        {running && !starting && !armed && !closing && <span className="app-tile-open" />}
        {(armed || closing) && <span className={`app-tile-ask ${closing ? "is-busy" : ""}`}>{closing ? t("Closing…") : t("Press {button} again", { button: faceLabel("x") })}</span>}
      </span>
    </button>
  );
}

function AddTile({ focused, onClick }: { focused: boolean; onClick: () => void }) {
  const label = t("Add app");
  return (
    <button type="button" className={`app-tile app-add ${focused ? "is-focused" : ""}`} onClick={onClick}
      aria-label={label} title={label} tabIndex={focused ? 0 : -1}>
      <span className="app-tile-frame">{PLUS}</span>
    </button>
  );
}

/**
 * Programs and sites, apart from the games: music, video, chat, browsers. Laid out like Home:
 * the selected app big on its own colour, a shelf below. They launch, switch and close like
 * games; time in them isn't playtime.
 */
export function Apps({ active }: { active: boolean }) {
  const games = useStore((s) => s.games);
  const running = useStore((s) => s.running);
  const closingIds = useStore((s) => s.closing);
  // Y searches among the apps: the shelf keeps only the matching ones, B shows them all again.
  const [query, setQuery] = useState<string | null>(null);
  const [searching, setSearching] = useState(false);
  const apps = useMemo(() => {
    const fold = (text: string) => text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLocaleLowerCase();
    const words = query ? fold(query).split(/\s+/).filter(Boolean) : [];
    return games
      .filter((g) => g.kind === "app" && !g.hidden)
      .filter((g) => words.every((word) => fold(g.name + " " + (g.site ?? "")).includes(word)))
      .sort((a, b) => compareAppsByUse(a, b, (x, y) => compareGames(x, y, locale())));
  }, [games, query]);
  const tiles = useMemo<Tile[]>(() => [...apps.map((app) => ({ kind: "app" as const, app })), { kind: "add" }], [apps]);
  const [selection, setSelection] = useState<{ id?: string | null; index: number }>({ index: 0 });
  const [armed, setArmed] = useState<string | null>(null);
  const [removing, setRemoving] = useState<Game | null>(null);
  const [adding, setAdding] = useState(false);
  const selectedIndex = selection.id === null ? tiles.length - 1
    : apps.findIndex((item) => item.id === selection.id);
  const i = selectedIndex >= 0 ? selectedIndex : Math.min(selection.index, tiles.length - 1);
  // Which side focus came from: the new tile swings in from there, as on Home.
  const [dir, setDir] = useState(1);
  const setIndex = (index: number) => {
    if (index !== i) setDir(index > i ? 1 : -1);
    setSelection({ id: apps[index]?.id ?? null, index });
  };
  const searchApps = (next: string | null) => {
    if (next === query) return;
    setQuery(next);
    setSelection({ index: 0 });
    if (i > 0) setDir(-1);
  };
  const tile = tiles[i];
  const app = tile.kind === "app" ? tile.app : undefined;
  const isRunning = !!app && running.some((r) => r.id === app.id);
  const closing = !!app && closingIds.includes(app.id);

  const rem = useRem();
  const reduceMotion = useReducedMotion();
  const wheel = useRef({ at: 0, delta: 0 });
  useEffect(() => api.on("app-focus-returned", (id) => {
    if (typeof id !== "string") return;
    const index = apps.findIndex((item) => item.id === id);
    if (index < 0) return;
    setSelection({ id, index });
  }), [apps]);

  useEffect(() => {
    if (!active) return;
    setSelected(app?.id ?? null);
    if (app) setFocus(app);
  }, [active, app]);
  useEffect(() => {
    setArmed(null);
    setRemoving(null);
  }, [i, isRunning, active]);

  const open = (n: number) => {
    const x = tiles[n];
    if (x.kind === "add") return setAdding(true);
    launch(x.app);
  };
  const options = (game: Game, n: number) => {
    setIndex(n);
    useStore.setState({ gameMenu: game });
  };
  const close = (a: Game) => {
    if (closingIds.includes(a.id)) return;
    if (armed !== a.id) return setArmed(a.id);
    setArmed(null);
    closeRunning(a.id);
  };

  useInput(
    (a) => {
      if (a === "y" || a === "search") return setSearching(true);
      if (a === "b" && query !== null) return searchApps(null);
      if (a === "menu" && app) return options(app, i);
      switch (a) {
        case "left":
          return i === 0 ? "edge" : setIndex(i - 1);
        case "right":
          return i >= tiles.length - 1 ? "edge" : setIndex(i + 1);
        case "a":
          open(i);
          return app ? "silent" : undefined;
        case "x":
          return app ? isRunning ? close(app) : setRemoving(app) : "edge";
        default:
          return false;
      }
    },
    Layer.view,
    active && !adding && !searching,
  );
  const hints: Hint[] = !app
    ? [["a", "Add app"], ["y", "Search"]]
    : isRunning
      ? [["a", "Resume"], ...(!closing ? [["x", armed ? "Confirm" : "Close app"] as Hint] : []), ["y", "Search"]]
      : [["a", "Open"], ["x", "Remove"], ["y", "Search"]];
  const searchHints: Hint[] = query !== null ? [...hints.map(([button, label]) => button === "y" ? [button, "Search apps"] as Hint : [button, label] as Hint), ["b", "Show all apps"]]
    : hints.map(([button, label]) => button === "y" ? [button, "Search apps"] as Hint : [button, label] as Hint);
  useHints(app ? [...searchHints, ["menu", "App options"]] : searchHints, Layer.view, active && !adding && !searching);

  // The focused tile sits first; the edge of the previous one peeks in from the left, dimmed.
  const step = (TILE_W + GAP) * rem;
  const extra = TILE_W * (FOCUS_SCALE - 1) * rem;
  const xOf = (n: number) => (n - i) * step + (n > i ? extra : 0);
  const tileList = tiles.map((x, n) => {
    const focused = n === i;
    const hidden = n < i - 1 || xOf(n) > 125 * rem;
    return <motion.div key={x.kind === "app" ? x.app.id : "add"} className="apps-slot" initial={false}
      animate={{ x: xOf(n), scale: focused ? FOCUS_SCALE : 1, opacity: hidden ? 0 : n === i - 1 ? 0.4 : 1 }}
      transition={reduceMotion ? { duration: 0 } : spring.rail}>{
    x.kind === "app" ? (
      <AppTile
        app={x.app}
        focused={n === i}
        nearby={n >= i - 1 && xOf(n) <= 150 * rem}
        running={running.some((r) => r.id === x.app.id)}
        starting={appStarting(running, x.app.id)}
        armed={armed === x.app.id}
        closing={closingIds.includes(x.app.id)}
        onClick={() => { setIndex(n); open(n); }}
        onOptions={() => options(x.app, n)}
      />
    ) : (
      <AddTile
        focused={n === i}
        onClick={() => { setIndex(n); open(n); }}
      />
    )}</motion.div>;
  });

  return (
    <main className={`apps-scene${app?.art.hero.length ? " has-art" : ""}`}>
      {!app?.art.hero.length && <AppsBackdrop app={app} />}
      <section className={`apps-hero${app?.site ? " is-web" : ""}`} key={`hero:${app?.id ?? "add"}`}>
        <h1 className="apps-hero-name" aria-label={app?.name}>
          {app?.art.logo.length ? <Img srcs={app.art.logo} trim className="apps-hero-logo" fallback={app.name} /> : app?.name ?? t("Add an app")}
        </h1>
        {!app && <div className="apps-hero-meta">{t("Programs, Microsoft Store apps and websites")}</div>}
      </section>
      {query !== null && <p className="apps-search-title" role="status">
        {t(apps.length ? "Results for «{query}»" : "No apps match «{query}»", { query })}</p>}
      {searching && <TextPrompt title={t("Search apps")} hint={t("Apps")} initial={query ?? ""} maxLength={60}
        onDone={(value) => { setSearching(false); if (value !== null) searchApps(value.trim() || null); }} />}
      <div className="apps-shelf" data-dir={dir > 0 ? "r" : "l"} onWheel={(event) => {
        // The wheel moves one tile at a time, as on Home's shelf.
        if (!active || event.ctrlKey) return;
        const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
        if (!delta) return;
        const now = performance.now();
        if (now - wheel.current.at > 160 || Math.sign(wheel.current.delta) !== Math.sign(delta)) wheel.current.delta = 0;
        wheel.current.at = now;
        wheel.current.delta += delta * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? event.currentTarget.clientWidth : 1);
        if (Math.abs(wheel.current.delta) < 48) return;
        const next = i + Math.sign(wheel.current.delta);
        wheel.current.delta = 0;
        if (next >= 0 && next < tiles.length) setIndex(next);
      }}>
        {tileList}
      </div>
      {adding && <AddApp onClose={() => setAdding(false)} />}
      <AnimatePresence>{active && removing && <AppRemovalConfirmation key={removing.id} name={removing.name}
        close={() => setRemoving(null)} confirm={async () => {
          await removeAppFromAster(removing);
          setRemoving(null);
        }} />}</AnimatePresence>
    </main>
  );
}
