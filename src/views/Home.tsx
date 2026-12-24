import { useShelfFocus } from "../useShelfFocus";
import { sampleHomeMotion, stopHomeMotionSample } from "../diagnostics";
import { shelf } from "../homeGames";
import { scheduleWhenGameIdle } from "../gameIdle";
import { CancelIcon } from "../components/ShortcutGlyph";
import { AnimatePresence, MotionConfig, motion, useIsPresent, useReducedMotion, type Variants } from "motion/react";
import { ShellGuideContext } from "../components/FirstVisitGuide";
import { useContext, useLayoutEffect, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { Cover } from "../components/Cover";
import { backgroundSources, preloadBackground } from "../components/Background";
import { artEdge, cancelPreloads, prepareThumbnails, Priority } from "../artLoader";
import { DOWNLOAD, Glyph, MOVE_ICON, SourceIcon, useFaceLabels } from "../components/Glyph";
import { cancelGameMove, useGameMove } from "../gameMove";
import { useCountdown } from "../countdown";
import { GamePassMark } from "../components/GamePassMark";
import { GameName } from "../components/GameName";
import { useHomeGameTheme } from "../components/GameTheme";
import { useHints } from "../components/Hints";
import { Img } from "../components/Img";
import { AchievementsStat, InstallStat, Stat } from "../components/Stat";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, railSpringAt, spring, useRem, useSettled } from "../motion";
import { useHandler } from "../hooks";
import { askCancel, closeRunning, gamePassGames, isGame, isPassTitle, openGameDetails, openGameMenu, refreshInstalledLibrary, setFocus, setSelected, sourceLabel, useStore } from "../store";
import type { Game } from "../types";
import { consoleAspect, useEmulationCoverAspects } from "../emulationCovers";
import { useHeroGameInfo } from "../gameInfo";
import { mergeGameMetadata } from "../components/GameMetadataEditor";
import { markHomeHandoff, releaseDepartingHero } from "../heroHandoff";
import { warmLibraryCovers } from "./Library";
import { useLayoutChanges } from "../layoutChanges";
import { installBarPercent, installLabel, lastPlayed, playedTime } from "../util";


/** Card geometry in rem; mirrors .shelf .cover in CSS. */
const CARD_W = 10.2;
const SQUARE_CARD_W = 15.925;
const GAP = 1.25;
const FOCUS_SCALE = 1.32;

type Button = "quit" | "progress" | "cancel";

// A running game has no close button here: it's closed from the Control Center.
// A game moving to another folder shows «Moving…» with the X beside it, the way a download does.
const buttonsFor = (game: Game | undefined, done: boolean, moving = false): Button[] =>
  game && moving ? ["progress", "cancel"] : game && !game.installed ? (done ? ["progress"] : ["progress", "cancel"]) : [];

const heroVariants: Variants = {
  enter: { opacity: 0 },
  show: { opacity: 1, transition: { staggerChildren: 0.045 } },
  exit: { opacity: 0, transition: { duration: 0.16 } },
};
const item: Variants = {
  enter: { opacity: 0, x: 28, filter: "blur(6px)" },
  show: { opacity: 1, x: 0, filter: "blur(0px)", transition: { duration: 0.55, ease } },
  exit: { opacity: 0, x: -16, transition: { duration: 0.16 } },
};

function Hero({ game, running, zone, btn, armed, onPress }: { game: Game; running: boolean; zone: string; btn: number; armed: boolean; onPress: (b: Button) => void }) {
  const hero = useRef<HTMLElement>(null);
  const present = useIsPresent();
  useLayoutEffect(() => {
    if (!present && hero.current) releaseDepartingHero(hero.current);
  }, [present]);
  const faceLabel = useFaceLabels();
  const played = game.playtimeMinutes;
  const lastSession = lastPlayed(game.lastPlayed);
  const gamePass = useStore(() => isPassTitle(game));
  const install = useStore((s) => s.installs[game.id]);
  const closing = useStore((s) => s.closing.includes(game.id));
  const move = useGameMove(game.id);
  useCountdown(install?.phase === "retrying" ? install.retryAt : undefined);
  const buttons = buttonsFor(game, install?.state === "done", !!move);
  // What the game's page shows in its header shows here too: asked for once the game stays a moment.
  const metadata = useStore((s) => s.settings?.aster?.gameMetadata?.[game.id]);
  const info = mergeGameMetadata(useHeroGameInfo(game) ?? null, metadata);
  const reduced = useReducedMotion();
  const eyebrow = useRef<HTMLDivElement>(null);
  const stats = useRef<HTMLDivElement>(null);
  useLayoutChanges(eyebrow, { reduced, crossfade: false, enterDelay: (n) => n * 90 });
  useLayoutChanges(stats, { reduced, enabled: !install });
  return (
    <motion.section ref={hero} className="hero" data-hero-game={game.id} variants={heroVariants} initial="enter" animate="show" exit="exit">
      <motion.div ref={eyebrow} className="hero-eyebrow" variants={item}>
        {gamePass ? <GamePassMark /> : game.emulationPlatform ? null : <SourceIcon source={game.source} />}
        <span>{gamePass ? "Xbox Game Pass" : sourceLabel(game)}</span>
        {game.tags?.includes("leaving") && <span className="hero-eyebrow-tag details-leaving">{t("Leaving soon")}</span>}
        {game.tags?.includes("new") && <span className="hero-eyebrow-tag">{t("New")}</span>}
        {info?.genres?.slice(0, 3).map((g) => <span key={g} className="hero-eyebrow-tag">{g}</span>)}
        {running && <span className="live"><span className="live-dot" />{t("Running")}</span>}
      </motion.div>
      <motion.div className="hero-title" variants={item}>
        <Img srcs={game.art.logo} className="hero-logo" trim fallback={<GameName name={game.name} />} />
      </motion.div>
      <motion.div ref={stats} className="hero-stats" variants={item}>
        {install ? (
          <InstallStat install={install} total={game.sizeBytes} />
        ) : (
          <>
            {Number.isFinite(played) && played > 0 && <Stat value={playedTime(played)} label={t("Played")} />}
            {lastSession && <Stat value={lastSession} label={t("Last played")} />}
            {game.achievements && <AchievementsStat a={game.achievements} />}
            {info?.metacritic != null ? <Stat value={String(info.metacritic)} label={t("Critic score")} /> : null}
            {info?.userScore != null ? <Stat value={String(info.userScore)} label={t("User score")} /> : null}
          </>
        )}
      </motion.div>
      {buttons.length > 0 && <motion.div className="hero-actions" variants={item}>
        {buttons.map((b, n) => (
          <button
            key={b}
            className={`btn ${b === "progress" ? "btn-play" : b === "quit" && (armed || closing) ? "btn-pill" : "btn-round"} ${b === "progress" ? "has-progress" : ""} ${(b === "cancel" && (move ? move.stopping : install?.state === "canceling")) || (b === "quit" && closing) ? "is-busy" : ""} ${zone === "hub" && n === btn ? "is-focused" : ""} ${b === "quit" && armed ? "is-armed" : ""}`}
            aria-label={b === "quit" ? t("Close game") : b === "cancel" ? t("Cancel") : undefined}
            style={b === "progress" ? ({ "--progress": (move ? move.percent : install ? installBarPercent(install) ?? 0 : 100) / 100 } as React.CSSProperties) : undefined}
            onClick={() => onPress(b)}
          >
            {b === "progress" ? (
              <>
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">{move ? MOVE_ICON : DOWNLOAD}</svg>
                {move ? move.label : install ? installLabel(install) : t("Installed")}
              </>
            ) : (
              <>
                {b === "cancel" ? <CancelIcon /> : <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round"><path d="M6 6l12 12M18 6 6 18" /></svg>}
                {b === "quit" && closing ? t("Closing…") : b === "quit" && armed ? t("Press {button} again", { button: faceLabel("a") }) : null}
              </>
            )}
          </button>
        ))}
      </motion.div>}
    </motion.section>
  );
}

/** The last card of the shelf: the whole library, a press away (Andrea, 16 Dec: «Libreria» only, no count). */
const LIBRARY_KEY = "library";
function LibraryCard({ focused, onClick, shelfFocus }: { shelfFocus: React.RefCallback<HTMLDivElement>; focused: boolean; onClick: () => void }) {
  return (
    <div className={`cover library-card ${focused ? "is-focused" : ""}`} role="button" aria-label={t("Library")} ref={focused ? shelfFocus : undefined} tabIndex={focused ? -1 : undefined} data-ui-click="" onClick={onClick}>
      <div className="cover-frame">
        <div className="library-card-inner">
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <rect x="3" y="3" width="7.5" height="7.5" rx="2" />
            <rect x="13.5" y="3" width="7.5" height="7.5" rx="2" />
            <rect x="3" y="13.5" width="7.5" height="7.5" rx="2" />
            <rect x="13.5" y="13.5" width="7.5" height="7.5" rx="2" />
          </svg>
          <span className="library-card-label">{t("Library")}</span>
        </div>
      </div>
    </div>
  );
}

export function Home({ active, measureMotion = active }: { active: boolean; measureMotion?: boolean }) {
  const games = useStore((s) => s.games);
  const loaded = useStore((s) => s.loaded);
  const square = useStore((s) => s.settings?.aster?.gameCoverShape === "square");
  const running = useStore((s) => s.running);
  const pins = useStore(s => s.settings?.aster?.homePinnedGames);
  const pinAdded = useStore(s => s.settings?.aster?.homePinAddedAt);
  const removed = useStore(s => s.settings?.aster?.homeRemovedAt);
  const sources = useStore(s => s.settings?.sources);
  const catalog = useStore((s) => s.catalog);
  const storeGames = useStore((s) => s.storeGames);
  // Just the ids: the progress itself ticks every moment, and only the tile and the hero show it.
  const installing = useStore((s) => Object.keys(s.installs).join());
  // Games on their way open the shelf, as tiles that fill up. Once a scan finds one in the
  // library, that copy takes its place.
  const list = useMemo(() => shelf(games, running, new Set(installing.split(",")), catalog, pins, sources, pinAdded, storeGames, removed),
    [games, running, installing, catalog, pins, sources, pinAdded, storeGames, removed]);
  const rem = useRem();
  const aspects = useEmulationCoverAspects(!square && games.some((game) => !!game.emulationPlatform));

  // Focus follows a game, not a slot: the shelf reorders when something gets played.
  const [wantKey, setFocusKey] = useState<string | null>(null);
  // Home can remain active behind the welcome screen or a running game.
  const visibleHome = active && measureMotion;
  useEffect(() => {
    if (!visibleHome) return;
    sampleHomeMotion("show");
    return stopHomeMotionSample;
  }, [visibleHome]);
  const shelfWheel = useRef({ delta: 0, at: 0 });
  const shelfMove = useRef({ at: -Infinity, interval: Infinity });
  const lastVisibleFirst = useRef<string | undefined>(undefined);
  const wasActive = useRef(active);
  const first = list[0]?.id;
  useEffect(() => {
    if (active) {
      if (!wasActive.current && first && lastVisibleFirst.current && first !== lastVisibleFirst.current) setFocusKey(null);
      lastVisibleFirst.current = first;
    }
    wasActive.current = active;
  }, [active, first]);
  // A finished install's tile hands focus to the library's copy.
  const focusKey = useMemo(() => {
    if (!wantKey || list.some(game => game.id === wantKey)) return wantKey;
    const pass = catalog.find(game => game.id === wantKey);
    if (pass) return gamePassGames(games, [pass])[0].id;
    const fromStore = storeGames[wantKey];
    if (!fromStore?.id.startsWith("msstore:") || !fromStore.sourceId) return wantKey;
    const pfn = fromStore.sourceId.toLowerCase();
    return list.find(game => game.source === "xbox" && game.installed && game.sourceId.toLowerCase() === pfn)?.id ?? wantKey;
  }, [wantKey, catalog, list, games, storeGames]);
  const [dir, setDir] = useState(1);
  const [zone, setZone] = useState<"rail" | "hub">("rail");
  const [btn, setBtn] = useState(0);

  const setupOpen = useStore(s => s.setupStep !== null);
  const shellGuide = useContext(ShellGuideContext);
  const shelfFocus = useShelfFocus(active && zone === "rail" && !setupOpen && !shellGuide);
  const keyAt = (i: number) => (i >= list.length ? LIBRARY_KEY : list[i].id);
  const found = focusKey === LIBRARY_KEY ? list.length : list.findIndex((entry) => entry.id === focusKey);
  // A game that leaves the row (removed from Home, uninstalled) hands the focus to the one now in its place.
  const lastIndex = useRef(0);
  const c = found >= 0 ? found : focusKey ? Math.min(lastIndex.current, list.length) : 0;
  lastIndex.current = c;
  const game = list[c];
  useHomeGameTheme(game?.id ?? null);
  const heroGame = useSettled(game, 70);
  // A game focused again while its hero is still fading out would get that same element back,
  // with its logo, stats and buttons stuck faded: every showing gets a key of its own.
  const showing = useRef<{ id: string | null; n: number }>({ id: null, n: 0 });
  if (heroGame && heroGame.id !== showing.current.id) showing.current = { id: heroGame.id, n: showing.current.n + 1 };
  const isRunning = !!game && running.some((r) => r.id === game.id);
  const done = useStore(s => !!game && s.installs[game.id]?.state === "done");
  const moving = !!useGameMove(game?.id);
  const buttons = buttonsFor(game, done, moving);
  const onItsWay = !!game && !game.installed;
  // Closing asks twice: the first press turns the button into "Press A again", the second
  // closes the game, and the button says so until it's gone.
  const [armed, setArmed] = useState(false);
  const closing = useStore((s) => !!game && s.closing.includes(game.id));
  useEffect(() => setArmed(false), [game?.id, isRunning]);
  useEffect(() => {
    if (!buttons.length) setZone("rail");
    if (btn >= buttons.length) setBtn(0);
  }, [buttons.length, btn]);

  // Closing setup clears the focus while Home stays mounted and active under it: take it back,
  // or the Home would come up without its game's art until the first move.
  const focusCleared = useStore((s) => s.focusId === null);
  // Back from another tab the focus moves at once: the background must not show the other tab's game first.
  const shown = useRef(false);
  useEffect(() => {
    if (!active) {
      shown.current = false;
      return;
    }
    setSelected(game?.id ?? null);
    if (game) setFocus(game, !shown.current);
    else useStore.setState({ focusId: null });
    shown.current = true;
  }, [active, game, focusCleared]);

  // A few seconds after the library is known (and again when it changes), the scaled copies of the
  // art are made in the background: the shelf's first, then every cover, then every background.
  useEffect(() => {
    if (!loaded) return;
    return scheduleWhenGameIdle(4000, () => {
      const shown = games.filter((g) => !g.hidden && isGame(g));
      const square = useStore.getState().settings?.aster?.gameCoverShape === "square";
      const cover = (g: Game) => ({ path: (square && g.art.squareCover?.length ? g.art.squareCover : g.art.cover)[0], edge: artEdge.cover() });
      const hero = (g: Game) => ({ path: g.art.hero[0], edge: artEdge.hero() });
      prepareThumbnails([...list.flatMap((g) => [hero(g), cover(g)]), ...shown.map(cover), ...shown.filter((g) => g.installed).map(hero)]);
      // …and the Library's first screen, at its tiles' own size, decoded before it is opened.
      warmLibraryCovers();
    });
  }, [loaded, games]);

  // The backgrounds of the games either side, decoded before they are selected. Those of games
  // run past are dropped from the queue.
  useEffect(() => {
    if (!active) return;
    const near = [list[c + 1], list[c - 1]];
    const far = [list[c + 2], list[c - 2]];
    cancelPreloads(new Set([...near, ...far].flatMap((entry) => entry ? backgroundSources(entry) : [])));
    for (const entry of near) preloadBackground(entry, Priority.near);
    for (const entry of far) preloadBackground(entry);
  }, [active, c, list]);

  // From the hero's own game, its store line, logo and stats move onto the page.
  const openFromHero = (g: Game) => {
    if (heroGame?.id === g.id) markHomeHandoff(g.id);
    openGameDetails(g);
  };
  // Stable handlers keep memo(Cover) working: with new arrow functions on every render, each press of the
  // pad re-rendered all twenty covers of the shelf (Andrea, 17 Dec: «ogni tanto il menu … soffre di qualche
  // piccolo rallentamento»).
  const coverOptions = useHandler((g: Game) => {
    const i = list.findIndex((item) => item.id === g.id);
    setZone("rail");
    if (i !== c) setDir(i > c ? 1 : -1);
    setFocusKey(g.id);
    openGameMenu(g, true);
  });
  const coverClick = useHandler((g: Game) => {
    const i = list.findIndex((item) => item.id === g.id);
    setZone("rail");
    if (i !== c) {
      setDir(i > c ? 1 : -1);
      setFocusKey(g.id);
    }
    openFromHero(g);
  });
  const press = (b: Button) => {
    if (!game) return;
    if (b !== "quit") setArmed(false);
    if (b === "progress") openFromHero(game);
    if (b === "cancel") {
      if (moving) cancelGameMove(game.id);
      else askCancel(game);
    }
    if (b === "quit") {
      if (closing) return;
      if (!armed) return setArmed(true);
      setArmed(false);
      closeRunning(game.id);
    }
  };
  const openLibrary = () => useStore.setState({ view: "library", detailsId: null });
  const move = (d: number) => {
    const next = c + d;
    if (next < 0 || next > list.length) return "edge" as const;
    const now = performance.now();
    shelfMove.current = { at: now, interval: now - shelfMove.current.at };
    if (visibleHome) sampleHomeMotion();
    setDir(d);
    setFocusKey(keyAt(next));
  };

  useInput(
    (a) => {
      if (!list.length) {
        if (a === "a") return void refreshInstalledLibrary();
        return false;
      }
      if (a === "menu" && game) return openGameMenu(game, true);
      if (zone === "hub") {
        if (a !== "a") setArmed(false);
        switch (a) {
          case "left":
            return btn > 0 ? setBtn(btn - 1) : "edge";
          case "right":
            return btn < buttons.length - 1 ? setBtn(btn + 1) : "edge";
          case "down":
          case "b":
            return setZone("rail");
          case "up":
            return "edge";
          case "a":
            return buttons[btn] ? press(buttons[btn]) : "edge";
          default:
            return false;
        }
      }
      switch (a) {
        case "left":
          return move(-1);
        case "right":
          return move(1);
        case "up":
          if (!buttons.length) return "edge";
          setBtn(0);
          return setZone("hub");
        case "down":
          return "edge";
        case "a":
          if (!game) return openLibrary();
          return openFromHero(game);
        default:
          return false;
      }
    },
    Layer.view,
    active,
  );
  useHints(
    !list.length
      ? [["a", "Scan again"], ["home", "Control Center"]]
      : !game
        ? [["a", "Open library"], ["y", "Search"], ["home", "Control Center"]]
      : onItsWay
        ? [["a", zone === "hub" && buttons[btn] === "cancel" ? "Cancel" : "Open"], ["y", "Search"], ["home", "Control Center"]]
        : zone === "hub" && buttons[btn] === "quit"
          ? closing
            ? [["home", "Control Center"]]
            : [["a", armed ? "Confirm" : "Close game"], ["home", "Control Center"]]
        : [["a", "Open"], ["menu", "Game options"], ["y", "Search"], ["home", "Control Center"]],
    Layer.view,
    active,
  );

  if (loaded && !list.length) {
    return (
      <main className="home">
        <div className="empty-state">
          <div className="eyebrow">{t("Nothing here yet")}</div>
          <h1>{t("No games found")}</h1>
          <p>
            {t("Aster reads your Steam, Epic Games, GOG, Xbox / Game Pass and Ubisoft Connect libraries. Install something in any of them, or add your own in Settings.")}
          </p>
          <button type="button" className="btn btn-play is-focused" onClick={refreshInstalledLibrary}><Glyph b="a" />{t("Scan again")}</button>
        </div>
      </main>
    );
  }

  // The focused card sits first, under the hero; the edge of the previous one peeks in from the left.
  const width = square ? SQUARE_CARD_W : CARD_W;
  const scale = square ? 1.09 : FOCUS_SCALE;
  // Andrea (173): with vertical covers an emulated game keeps its console's box shape at the height of
  // the PC covers, so some cards are wider and some narrower; with square covers every card is square.
  const widthOf = (g: Game | null | undefined) => !square && g?.emulationPlatform
    ? CARD_W * 1.5 * consoleAspect(aspects, g.emulationPlatform) : width;
  const starts: number[] = [];
  // One more place after the games: the library card.
  for (let i = 0, at = 0; i <= list.length; i++) {
    starts.push(at);
    at += (widthOf(list[i]) + GAP) * rem;
  }
  const extra = widthOf(list[c]) * (scale - 1) * rem;
  const xOf = (i: number) => starts[i] - starts[c] + (i > c ? extra : 0);
  const shelfMotion = performance.now() - shelfMove.current.at < 140
    ? { type: "spring" as const, ...railSpringAt(shelfMove.current.interval) } : spring.rail;

  return (
    <main className={`home zone-${zone}${square ? " has-square-shelf" : ""}`}
      style={square ? {
        "--home-shelf-square-width": `${width}rem`,
        "--home-shelf-square-focus-height": `${width * scale}rem`,
      } as CSSProperties : undefined}>
      <div className="hero-layer">
      <AnimatePresence mode="popLayout" initial={false}>
        {heroGame && (
          <Hero
            key={`${heroGame.id}:${showing.current.n}`}
            game={heroGame}
            running={running.some((r) => r.id === heroGame.id)}
            zone={zone}
            btn={btn}
            armed={armed}
            onPress={(b) => {
              setZone("hub");
              setBtn(buttons.indexOf(b));
              press(b);
            }}
          />
        )}
      </AnimatePresence>
      </div>

      <MotionConfig reducedMotion="never">
      <div className="shelf" data-dir={dir > 0 ? "r" : "l"} onWheel={(event) => {
        if (!active || event.ctrlKey) return;
        const horizontal = Math.abs(event.deltaX) > Math.abs(event.deltaY);
        const delta = horizontal ? event.deltaX : event.deltaY;
        if (!delta) return;
        // Leave vertical wheel input to a scrollable page if this shelf is embedded in one.
        if (!horizontal) {
          for (let parent = event.currentTarget.parentElement; parent; parent = parent.parentElement) {
            if (parent.scrollHeight > parent.clientHeight + 1 && /^(auto|scroll)$/.test(getComputedStyle(parent).overflowY)) return;
          }
        }
        const wheel = shelfWheel.current;
        const now = performance.now();
        if (now - wheel.at > 160 || Math.sign(wheel.delta) !== Math.sign(delta)) wheel.delta = 0;
        wheel.at = now;
        wheel.delta += delta * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? event.currentTarget.clientWidth : 1);
        if (Math.abs(wheel.delta) >= 48) {
          move(Math.sign(wheel.delta));
          wheel.delta = 0;
        }
      }}>
        <motion.div className="shelf-glow" animate={{ x: 0 }} transition={spring.rail} />
        {list.map((g, i) => {
          const focused = i === c;
          // Only the edge of the previous card shows, dimmed, so the shelf shows it goes on that way.
          const peek = i === c - 1;
          const hidden = i < c - 1 || xOf(i) > 125 * rem;
          const opacity = hidden ? 0 : peek ? (zone === "hub" ? 0.2 : 0.4) : zone === "hub" && !focused ? 0.45 : 1;
          return (
            <motion.div
              key={g.id}
              className="shelf-slot"
              style={!square && g.emulationPlatform ? { width: `${widthOf(g)}rem` } : undefined}
              initial={false}
              animate={{ x: xOf(i), scale: focused ? scale : 1, opacity }}
              transition={shelfMotion}
            >
              <Cover shelfFocus={shelfFocus}
                game={g}
                focused={focused && zone === "rail"}
                running={running.some((r) => r.id === g.id)}
                playingDot
                className={focused ? "is-current" : ""}
                aspect={!square && g.emulationPlatform ? consoleAspect(aspects, g.emulationPlatform) : undefined}
                // A game without its box still shows its square cover inside the box's frame, as in Emulation.
                shape={!square && g.emulationPlatform ? "original" : undefined}
                lazy={i > 10}
                onOptions={coverOptions}
                onClick={coverClick}
              />
            </motion.div>
          );
        })}
        {(() => {
          const i = list.length;
          const focused = i === c;
          const peek = i === c - 1;
          const hidden = i < c - 1 || xOf(i) > 125 * rem;
          const opacity = hidden ? 0 : peek ? (zone === "hub" ? 0.2 : 0.4) : zone === "hub" && !focused ? 0.45 : 1;
          return (
            <motion.div key={LIBRARY_KEY} className="shelf-slot" initial={false}
              animate={{ x: xOf(i), scale: focused ? scale : 1, opacity }} transition={shelfMotion}>
              <LibraryCard shelfFocus={shelfFocus} focused={focused && zone === "rail"} onClick={() => {
                setZone("rail");
                if (!focused) {
                  setDir(1);
                  setFocusKey(LIBRARY_KEY);
                }
                openLibrary();
              }} />
            </motion.div>
          );
        })()}
      </div>
      </MotionConfig>
    </main>
  );
}

