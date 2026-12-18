import { isEmulatedGame } from "./libraryView";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { artEdge, preloadImages, prepareThumbnails, Priority } from "../artLoader";
import { AsterEye } from "../components/AsterEye";
import { Cover, coverPath, coverPreloadSrc } from "../components/Cover";
import { GameName } from "../components/GameName";
import { useHints } from "../components/Hints";
import { Img } from "../components/Img";
import { AchievementsStat, Stat } from "../components/Stat";
import { api } from "../api";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease } from "../motion";
import { isGame, openGameDetails, openGameMenu, setFocus, setSelected, useStore } from "../store";
import { mostPlayedGenre, tonightPicks, type TonightPick, type TonightReason } from "../tonight";
import type { Game } from "../types";
import { lastPlayed, playedTime, size } from "../util";
import "./tonight.css";

const TITLES: Record<TonightReason, () => string> = {
  resume: () => t("You are playing it"),
  leaving: () => t("Leaving Game Pass"),
  almost: () => t("Almost at 100%"),
  complete: () => t("To complete"),
  unfinished: () => t("Left halfway"),
  fresh: () => t("Just added"),
  trending: () => t("Trending now"),
  released: () => t("Just released"),
  favorite: () => t("One of your favourites"),
  genre: () => t("Your genre lately"),
  backlog: () => t("Never started"),
  classic: () => t("An old love"),
};

/** What I say changes with the hour: nobody is offered "tonight" at breakfast. */
const VOICE = {
  morning: () => t("This morning I would start with one of these."),
  afternoon: () => t("This afternoon I would play one of these."),
  evening: () => t("Tonight I would play one of these."),
  night: () => t("At this hour I would play one of these."),
};
/** The page's own entry (0,36 s) is over before I speak. */
const BUBBLE_WAIT = 400;
/** The words start once the bubble has nearly finished growing: four steps of the 45 ms between two words. */
const BUBBLE_WORDS_AFTER = 4;

function TonightBubble({ voice, anchor, reduced }: {
  voice: string;
  anchor: { x: number; y: number; tail: number };
  reduced: boolean | null;
}) {
  const box = useRef<HTMLParagraphElement>(null);
  const words = useMemo(() => voice.trim().split(/\s+/), [voice]);
  const [split, setSplit] = useState(words.length);
  useLayoutEffect(() => {
    const bubble = box.current;
    const context = document.createElement("canvas").getContext("2d");
    if (!bubble || !context) return;
    let live = true;
    const measure = () => {
      if (!live) return;
      const style = getComputedStyle(bubble);
      const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
      const available = Math.min(62 * rem, document.documentElement.clientWidth - 2 * anchor.x)
        - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      context.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
      context.letterSpacing = style.letterSpacing === "normal" ? "0px" : style.letterSpacing;
      if (context.measureText(words.join(" ")).width <= available) return setSplit(words.length);
      let best = words.length;
      let shortest = Infinity;
      for (let at = 1; at < words.length; at++) {
        const first = context.measureText(words.slice(0, at).join(" ")).width;
        const second = context.measureText(words.slice(at).join(" ")).width;
        const longest = Math.max(first, second);
        if (longest < shortest) {
          shortest = longest;
          best = at;
        }
      }
      setSplit(best);
    };
    measure();
    void document.fonts.ready.then(measure);
    window.addEventListener("resize", measure);
    return () => {
      live = false;
      window.removeEventListener("resize", measure);
    };
  }, [words, anchor.x]);

  const line = (start: number, end: number) => <span className="tonight-bubble-line" aria-hidden="true">
    {reduced ? words.slice(start, end).join(" ") : words.slice(start, end).map((word, i) =>
      <span key={start + i} className="ui-speech-word" style={{ "--i": BUBBLE_WORDS_AFTER + start + i } as CSSProperties}>{i > 0 ? " " : ""}{word}</span>)}
  </span>;
  return <motion.p ref={box} className="tonight-bubble"
    style={{ left: anchor.x, top: anchor.y, "--tail-x": `${anchor.tail}px`, "--bubble-x": `${anchor.x}px` } as CSSProperties}
    // The words become visible after the bubble has finished opening from its tail.
    initial={reduced ? { opacity: 0 } : { opacity: 0, scale: .72 }} animate={{ opacity: 1, scale: 1 }}
    exit={reduced ? { opacity: 0, transition: { duration: .2 } } : { opacity: 0, scale: .92, transition: { duration: .2, ease: [.4, 0, 1, 1] } }}
    transition={reduced ? { duration: .2 } : { duration: .36, ease: [.16, 1, .3, 1] }}>
    <span className="tonight-bubble-accessible">{voice}</span>
    {line(0, split)}
    {split < words.length && line(split, words.length)}
  </motion.p>;
}
/** How long the greeting stays before I start talking about the game in focus, if nobody moves first. */
const GREETING_HOLD = 4200;
/** The selection has to rest this long on a game before I say something about it: running along the row says nothing. */
const COMMENT_SETTLE = 450;
const dayPart = (hour: number): keyof typeof VOICE => hour >= 5 && hour < 12 ? "morning" : hour < 18 && hour >= 12 ? "afternoon" : hour >= 18 && hour < 23 ? "evening" : "night";

/** Where a game is going strong right now. */
type Trend = "steam" | "pass" | "played";
/** A title as the charts and the stores both spell it: letters and digits only. */
const titleKey = (name: string) => name.normalize("NFKD").toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "");

/** The one line that says why this game, built from what Aster knows about it. */
function why({ game, reason, genre }: TonightPick, trend?: Trend): string {
  const time = game.playtimeMinutes > 0 ? t("{time} played", { time: playedTime(game.playtimeMinutes) }) : "";
  const when = lastPlayed(game.lastPlayed);
  const last = when ? t("last time: {when}", { when }) : "";
  const share = t("{percent}% of the achievements are yours", { percent: Math.round(game.achievements?.percent ?? 0) });
  const facts = reason === "almost" ? [share, last]
    : reason === "complete" ? [share, time]
    : reason === "fresh" ? [t("installed and not opened yet")]
    : reason === "backlog" ? (game.installed ? [t("waiting on your disk"), game.sizeBytes && !isEmulatedGame(game) ? size(game.sizeBytes) : ""] : [t("in your library, not installed yet")])
    : reason === "trending" ? [trend === "played" ? t("among the most played on Steam right now") : trend === "steam" ? t("among the best sellers on Steam") : t("among the most played on Game Pass"), time]
    : reason === "released" ? [t("it came out not long ago"), time]
    : reason === "leaving" ? [t("it leaves Game Pass soon"), time]
    : reason === "genre" ? [genre, time]
    : [time, last];
  return facts.filter(Boolean).join(" · ");
}

/** What I say about the game in focus, in my own voice and with its name. */
function say({ game, reason, genre }: TonightPick, trend?: Trend): string {
  const name = game.name;
  switch (reason) {
    case "resume": return t("You are in the middle of {name}: I would pick it up from there.", { name });
    case "leaving": return t("{name} is about to leave Game Pass: I would play it while it is there.", { name });
    case "almost": return t("{name} is a few achievements from done: I would close it.", { name });
    case "complete": return t("In {name} the bulk is done: I would go back for what is left.", { name });
    case "unfinished": return t("You left {name} halfway: I would give it another chance.", { name });
    case "fresh": return t("{name} was just added and you haven't played it yet. What are you waiting for?", { name });
    case "trending": return trend === "played" ? t("Right now {name} is among the games everybody is playing.", { name })
      : trend === "steam" ? t("Right now {name} is among the best sellers on Steam.", { name })
      : t("Right now {name} is among the most played on Game Pass.", { name });
    case "released": return t("{name} came out not long ago: I would try it while people talk about it.", { name });
    case "favorite": return t("{name} is one of your favourites, and you have not opened it for a while.", { name });
    case "genre": return t("You’ve been playing a lot in the ‘{genre}’ genre lately. I’d try {name}.", { name, genre: genre ?? "" });
    case "backlog": return t("{name} has been waiting for you: you never started it.", { name });
    case "classic": return t("You gave {name} {time}: I would go round once more.", { name, time: playedTime(game.playtimeMinutes) });
  }
}

/** The row for one turn of the page: games not seen yet while a full row of them is left, the whole library after that. */
function deal(pool: Game[], seen: string[], now: number, turn: number, trending: ReadonlySet<string>) {
  const genre = mostPlayedGenre(pool, now);
  const fresh = tonightPicks(pool.filter((game) => !seen.includes(game.id)), now, turn, 8, trending, genre);
  return fresh.length >= 8 || !seen.length ? fresh : tonightPicks(pool, now, turn, 8, trending, genre);
}
/** What X leaves behind: the games shown so far, or nothing once fewer than a full row would be left. */
function turned(pool: Game[], seen: string[], picks: TonightPick[]) {
  const passed = [...(picks.some(({ game }) => seen.includes(game.id)) ? [] : seen), ...picks.map(({ game }) => game.id)];
  return pool.filter((game) => !passed.includes(game.id)).length >= 8 ? passed : [];
}

/** "What do I play now?": a handful of games from the library, each proposed for its own reason. */
export function Tonight({ active }: { active: boolean }) {
  const games = useStore((state) => state.games);
  const steamTop = useStore((state) => state.steamStore?.shelves.find((shelf) => shelf.id === "top")?.games);
  // What people are playing right now (Steam's public chart, asked at most once an hour): the web's viral games.
  const [played, setPlayed] = useState<{ appId: number; name: string }[]>([]);
  useEffect(() => {
    if (!active) return;
    let live = true;
    api.steamTrending().then((list) => { if (live) setPlayed(list); }, () => {});
    return () => { live = false; };
  }, [active]);
  // Andrea, 10 Dec (E55): «nella pagina per te usa sempre le cover quadrate», whatever the Settings choice.
  const square = true;
  const reduced = useReducedMotion();
  // The day decides where each list starts, so tomorrow's evening differs from tonight's; X turns the page.
  const [turn, setTurn] = useState(() => Math.floor(Date.now() / 86_400_000) % 5);
  const now = useMemo(() => Math.floor(Date.now() / 1000), [turn]);
  // What X has already turned past: «Other ideas» brings other games until the library has gone round once.
  const [seen, setSeen] = useState<string[]>([]);
  // The whole library: every reason looks only at what is installed, except the games trending right now,
  // which are proposed even when still to install (Andrea, 9 Dec; tonight.ts).
  const pool = useMemo(() => games.filter((game) => !game.hidden && isGame(game)), [games]);
  // The library's games that the stores list at the top right now, and where.
  const trends = useMemo(() => {
    const top = new Set((steamTop ?? []).map((game) => game.steamAppId).filter(Boolean));
    const playedIds = new Set(played.map((game) => game.appId));
    // Games bought in another store are recognised by their title.
    const playedNames = new Set(played.map((game) => titleKey(game.name)).filter((key) => key.length > 2));
    const found = new Map<string, Trend>();
    for (const game of pool) {
      if ((game.steamAppId && playedIds.has(game.steamAppId)) || playedNames.has(titleKey(game.name))) found.set(game.id, "played");
      else if (game.steamAppId && top.has(game.steamAppId)) found.set(game.id, "steam");
      else if (game.tags?.includes("popular")) found.set(game.id, "pass");
    }
    return found;
  }, [pool, steamTop, played]);
  const trending = useMemo(() => new Set(trends.keys()), [trends]);
  const picks = useMemo(() => deal(pool, seen, now, turn, trending), [pool, seen, now, turn, trending]);
  // The greeting follows the clock each time the page is opened, not the last turn of the page.
  const hour = useMemo(() => new Date().getHours(), [active, turn]);
  const [wanted, setWanted] = useState<string | null>(null);
  const [dir, setDir] = useState<"l" | "r">("r");
  const found = picks.findIndex(({ game }) => game.id === wanted);
  const at = found < 0 ? 0 : found;
  const pick = picks[at] as TonightPick | undefined;
  const game = pick?.game;

  useEffect(() => {
    if (!active) return;
    setSelected(game?.id ?? null);
    if (game) setFocus(game);
  }, [active, game]);

  // The covers of this row and of the next one are made ready ahead, at the size the Library already keeps:
  // «Other ideas» then finds its covers decoded instead of asking for each as it appears.
  const edge = artEdge.tile() || artEdge.cover();
  const ahead = useMemo(() => deal(pool, turned(pool, seen, picks), now, turn + 1, trending), [pool, seen, picks, now, turn, trending]);
  useEffect(() => {
    const row = picks.map((item) => item.game);
    const next = ahead.map((item) => item.game);
    prepareThumbnails([...row, ...next].map((item) => ({ path: coverPath(item, square, true) ?? "", edge })), "tonight");
    preloadImages(row.map((item) => coverPreloadSrc(item, square, edge, true)), Priority.near, "tonight");
    preloadImages(next.map((item) => coverPreloadSrc(item, square, edge, true)), Priority.preload, "tonight");
  }, [picks, ahead, square, edge]);

  // What I say hangs from the «a» in the bar, as a bubble: I am already up there, a second me beside the line was one too many.
  const stage = useRef<HTMLElement>(null);
  const [anchor, setAnchor] = useState<{ x: number; y: number; tail: number }>();
  useLayoutEffect(() => {
    if (!active) { setAnchor(undefined); return; }
    const read = () => {
      const logo = document.querySelector(".topbar .aster-brand .accented-aster-logo-head") ?? document.querySelector(".topbar .aster-brand");
      const box = stage.current?.getBoundingClientRect();
      const mark = logo?.getBoundingClientRect();
      if (!box || !mark?.width) return undefined;
      return { x: Math.round(mark.left - box.left), y: Math.round(mark.bottom - box.top), tail: Math.round(mark.width / 2) };
    };
    // I speak once the page is in and the «a» stands still: the bubble is born where it will stay, and never
    // moves while it opens. The bar slides when the tab changes, so the place is read until it stops changing.
    const started = performance.now();
    let frame = 0, still = 0, before = "";
    const watch = () => {
      const place = read();
      const key = place ? `${place.x},${place.y},${place.tail}` : "";
      still = key && key === before ? still + 1 : 0;
      before = key;
      const waited = performance.now() - started;
      if (place && still >= 3 && waited >= BUBBLE_WAIT) return setAnchor(place);
      if (waited < 3000) frame = requestAnimationFrame(watch);
    };
    frame = requestAnimationFrame(watch);
    const resized = () => { const place = read(); if (place) setAnchor((current) => current && place); };
    window.addEventListener("resize", resized);
    return () => { cancelAnimationFrame(frame); window.removeEventListener("resize", resized); };
  }, [active, !!game]);

  // First the greeting; then, once the selection rests on a game, what I think of that one. Opening the page
  // again starts from the greeting.
  const [comment, setComment] = useState<string | null>(null);
  const moved = useRef(false);
  useEffect(() => {
    if (active) return;
    moved.current = false;
    setComment(null);
  }, [active]);
  const trend = game ? trends.get(game.id) : undefined;
  useEffect(() => {
    if (!active || !pick) return;
    const timer = window.setTimeout(() => setComment(say(pick, trend)), moved.current ? COMMENT_SETTLE : GREETING_HOLD);
    return () => window.clearTimeout(timer);
  }, [active, pick?.game.id, pick?.reason, trend]); // eslint-disable-line react-hooks/exhaustive-deps

  const open = useCallback((item: Game) => { setWanted(item.id); openGameDetails(item); }, []);
  const options = useCallback((item: Game) => { setWanted(item.id); openGameMenu(item); }, []);

  useInput((action) => {
    if (!pick) return false;
    if (action === "left" || action === "right") {
      const next = picks[at + (action === "left" ? -1 : 1)];
      if (!next) return "edge";
      moved.current = true;
      setDir(action === "left" ? "l" : "r");
      return setWanted(next.game.id);
    }
    if (action === "up" || action === "down") return "edge";
    if (action === "a") return open(pick.game);
    if (action === "menu") return options(pick.game);
    if (action === "x") {
      moved.current = true;
      setWanted(null);
      // Fewer than a full row left: the round starts again, so the row is never down to a game or two.
      setSeen(turned(pool, seen, picks));
      return setTurn((value) => value + 1);
    }
    return false;
  }, Layer.view, active);
  useHints(pick ? [["a", "Open"], ["x", "Other ideas"], ["menu", "Game options"], ["home", "Control Center"]] : [["home", "Control Center"]],
    Layer.view, active);

  if (!pick || !game) return <main className="tonight tonight-empty" aria-label={t("For you")}>
    <AsterEye mood="thinking" size="5.2rem" />
    <h1>{t("I have nothing to suggest yet")}</h1>
    <p>{t("Install a game or play one for a while: I will start from there.")}</p>
  </main>;

  const voice = comment ?? VOICE[dayPart(hour)]();
  // «Other ideas» deals a new row: the covers on the table slide away to the left one after the other, the new
  // ones come in from the right the same way. Only transform and opacity move; with reduced motion they fade.
  const card = {
    in: { opacity: 0, x: reduced ? 0 : 56 },
    rest: { opacity: 1, x: 0, transition: { duration: reduced ? .2 : .38, ease: [.16, 1, .3, 1] as const } },
    out: { opacity: 0, x: reduced ? 0 : -40, transition: { duration: reduced ? .16 : .18, ease: [.4, 0, 1, 1] as const } },
  };
  return <main ref={stage} className="tonight" aria-label={t("For you")} data-dir={dir}>
    <AnimatePresence mode="wait">
      {active && anchor && <TonightBubble key={voice} voice={voice} anchor={anchor} reduced={reduced} />}
    </AnimatePresence>
    <section className="tonight-hero">
      {/* Only the lines about the game change with the selection: the outgoing ones fade under the incoming. */}
      <AnimatePresence mode="wait" initial={false}>
        <motion.div key={game.id} className="tonight-pick" initial={{ opacity: 0, y: reduced ? 0 : 10 }} animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0 }} transition={{ duration: .24, ease }}>
          <p className="tonight-reason">{TITLES[pick.reason]()}</p>
          <div className="hero-title"><Img srcs={game.art.logo} className="hero-logo" trim fallback={<GameName name={game.name} />} /></div>
          <p className="tonight-why">{why(pick, trend)}</p>
          <div className="hero-stats">
            {game.playtimeMinutes > 0 && <Stat value={playedTime(game.playtimeMinutes)} label={t("Played")} />}
            {game.achievements && <AchievementsStat a={game.achievements} />}
            {game.installed && !isEmulatedGame(game) && <Stat value={size(game.sizeBytes)} label={t("On disk")} />}
          </div>
        </motion.div>
      </AnimatePresence>
    </section>
    <AnimatePresence mode="wait" initial={false}>
      <motion.div key={turn} className="tonight-rail" role="list" initial="in" animate="rest" exit="out"
        variants={{ rest: { transition: { staggerChildren: reduced ? 0 : .045 } }, out: { transition: { staggerChildren: reduced ? 0 : .022 } } }}>
        {picks.map((item, index) => <div key={item.game.id} role="listitem" className={`tonight-slot${index === at ? " is-current" : ""}`}>
          <motion.div className="tonight-deal" variants={card}>
            <Cover game={item.game} focused={active && index === at} onClick={open} onOptions={options} artEdge={edge} alwaysSquare />
            <span className="tonight-slot-reason">{TITLES[item.reason]()}</span>
          </motion.div>
        </div>)}
      </motion.div>
    </AnimatePresence>
  </main>;
}
