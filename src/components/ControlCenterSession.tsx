import { useEffect, useMemo, useState } from "react";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { achievementSource } from "../achievementLinks";
import { readAchievementList, readSavedAchievements, rememberAchievements, type AchievementRead } from "../gameInfo";
import { newestLaunches } from "../homeGames";
import { locale, t } from "../i18n";
import { lastPlayed, playtime } from "../util";
import { useInput } from "../input";
import { isCatalog, isGame, isStoreItem, openSignIn, steamAchievementSession, useStore } from "../store";
import type { Game, Running } from "../types";
import { AchievementList, TROPHY } from "./AchievementList";
import { useHints } from "./Hints";
import { Img } from "./Img";
import { CarouselPicture, carouselMotion, decodePicture, pictureSources, readyPicture, useCarousel } from "./ControlCenterCarousel";
import "./control-center-session.css";

type ActiveSession = { game: Game; running: Running };
const emptyAchievements: AchievementRead = { list: null, error: null, catalogOnly: false };
const expiry = 35_000;
const achievementCache = new Map<string, { result: AchievementRead; expires: number }>();
const requests = new Map<string, Promise<AchievementRead>>();

// A Steam name can be absent or shared. Invalidate on a new account
// snapshot, including a sign-out and return between two renders.
let cachedSession = steamAchievementSession();
useStore.subscribe(() => {
  if (cachedSession === steamAchievementSession()) return;
  cachedSession = steamAchievementSession();
  for (const key of achievementCache.keys()) if (key.startsWith("steam:")) achievementCache.delete(key);
  for (const key of requests.keys()) if (key.startsWith("steam:")) requests.delete(key);
});

export function chooseActiveSession(running: Running[], games: Game[]): ActiveSession | null {
  for (const entry of newestLaunches(running)) {
    const game = games.find((item) => item.id === entry.id);
    if (game && isGame(game)) return { game, running: entry };
  }
  return null;
}

function useActiveSession() {
  const running = useStore((state) => state.running);
  const games = useStore((state) => state.games);
  return useMemo(() => chooseActiveSession(running, games), [running, games]);
}

function loadAchievements(id: string, source: Game["source"], key: string, allowPublicCatalog: boolean) {
  const running = requests.get(key);
  if (running) return running;
  const request: Promise<AchievementRead> = readAchievementList(id, source, allowPublicCatalog).then((result) => {
    if (result.list && requests.get(key) === request) {
      if (source !== "epic" || result.catalogOnly) achievementCache.set(key, { result, expires: Date.now() + expiry });
      else achievementCache.delete(key);
    }
    return result;
  }).finally(() => {
    if (requests.get(key) === request) requests.delete(key);
  });
  requests.set(key, request);
  return request;
}

function useSessionAchievements(game: Game, requested = false) {
  const credentials = useStore((state) => game.source === "steam" ? state.accounts?.steam.connected : state.accounts?.xboxGamertag);
  const supported = !isCatalog(game) && !isStoreItem(game) && achievementSource(game);
  const canLoad = supported && (requested || (game.source === "steam" || game.source === "xbox" ? !!(credentials || game.achievements) : true));
  const allowPublicCatalog = game.source === "epic" && requested;
  const cacheKey = allowPublicCatalog ? `${game.id}|catalog` : game.id;
  const [revision, setRevision] = useState(0);
  const session = useStore(() => game.source === "steam" ? steamAchievementSession() : 0);
  const [state, setState] = useState(() => ({
    session, result: (canLoad ? achievementCache.get(cacheKey)?.result : undefined) ?? emptyAchievements,
  }));
  useEffect(() => {
    if (!canLoad) { setState({ session, result: emptyAchievements }); return; }
    let active = true;
    const current = () => active && (game.source !== "steam" || session === steamAchievementSession());
    const refresh = () => {
      if (!current()) return;
      const cached = achievementCache.get(cacheKey);
      if (cached?.expires && cached.expires > Date.now()) {
        setState({ session, result: cached.result });
        return;
      }
      void loadAchievements(game.id, game.source, cacheKey, allowPublicCatalog).then(result => {
        if (!current()) return;
        setState(previous => ({
          session,
          result: !result.list && game.source !== "epic" && previous.session === session
            ? { ...previous.result, error: result.error } : result,
        }));
        if (result.list && !result.catalogOnly) rememberAchievements(game.id, result.list);
      });
    };
    // As on the game's page: the list kept on this PC from the last read shows at once, and Steam's answer
    // replaces it when it comes. It never replaces a list already on screen.
    if (!achievementCache.get(cacheKey)) {
      void readSavedAchievements(game.id, game.source).then((list) => {
        if (!list || !current()) return;
        setState((previous) => previous.session === session && previous.result.list
          ? previous : { session, result: { list, error: null, catalogOnly: false } });
      });
    }
    refresh();
    const timer = window.setInterval(refresh, expiry);
    return () => { active = false; window.clearInterval(timer); };
  }, [canLoad, credentials, game.id, game.source, cacheKey, allowPublicCatalog, revision, session]);
  const visible = state.session === session && canLoad ? state.result : emptyAchievements;
  return { ...visible, supported, refresh: () => {
    if (game.source === "steam" && session !== steamAchievementSession()) return;
    // The list on screen stays while it is read again.
    achievementCache.delete(cacheKey);
    setRevision(value => value + 1);
  } };
}

function useElapsed(start: number) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!Number.isFinite(start) || start <= 0) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [start]);
  if (!Number.isFinite(start) || start <= 0 || start > now / 1000 + 2) return null;
  const seconds = Math.max(0, Math.floor(now / 1000 - start));
  const parts = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  const two = new Intl.NumberFormat(locale(), { minimumIntegerDigits: 2, useGrouping: false });
  return (parts[0] ? [parts[0].toLocaleString(locale()), two.format(parts[1])] : [parts[1].toLocaleString(locale())]).concat(two.format(parts[2])).join(":");
}

function SessionPreview({ session }: { session: ActiveSession }) {
  const { game, running } = session;
  return <div className="cc-session-preview">
    <span className="cc-session-backdrop" aria-hidden="true"><Img srcs={game.art.hero} /></span>
    <b>{game.name}</b>
    {running.detected ? <SessionStats session={session} /> :
      <span className="cc-session-time"><span className="live-dot" />{t("Running")}</span>}
  </div>;
}

function SessionStats({ session: { game, running } }: { session: ActiveSession }) {
  const elapsed = useElapsed(running.startedAt);
  const achievements = useSessionAchievements(game);
  const unlocked = achievements.list?.filter((item) =>
    item.unlocked && item.unlockedAt != null && item.unlockedAt >= running.startedAt
  ).length ?? 0;
  return <div className="cc-session-summary">
    {elapsed && <time className="cc-session-time" aria-label={t("Session length")}><span className="live-dot" />{elapsed}</time>}
    {game.playtimeMinutes > 0 && <time aria-label={t("Playtime")}>{playtime(game.playtimeMinutes)}</time>}
    {unlocked > 0 && <span className="cc-session-unlocked" aria-label={t("Achievements") + ": " + unlocked}>
      <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7">{TROPHY}</svg>{unlocked}
    </span>}
  </div>;
}

function useRecentGames(enabled: boolean) {
  const games = useStore(state => state.games);
  return useMemo(() => {
    if (!enabled) return [];
    const now = Date.now() / 1000;
    return games.filter(game => isGame(game) && !game.hidden &&
      !!game.lastPlayed && game.lastPlayed > 0 && game.lastPlayed <= now)
      .sort((a, b) => b.lastPlayed! - a.lastPlayed! || a.id.localeCompare(b.id)).slice(0, 6);
  }, [enabled, games]);
}

export function GameSessionPreview({ selected, select, open, inside, onPaged }: {
  selected?: string | null; select: (id: string) => void; open: (id: string) => void;
  /** Browsing the games inside the widget: the dots take the pad and the pages stop turning. */
  inside: boolean;
  onPaged: (paged: boolean) => void;
}) {
  const session = useActiveSession();
  const recent = useRecentGames(!session);
  const paged = !session && recent.length > 1;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => onPaged(paged), [paged]);
  if (session) return <SessionPreview key={session.game.id} session={session} />;
  if (!recent.length) return <div className="cc-widget-state"><p>{t("No recently played games")}</p></div>;
  return <RecentGames games={recent} selected={selected} select={select} open={open} inside={inside} />;
}

const gamePicture = (game: Game) => pictureSources([...game.art.hero, ...game.art.cover]);

/** The recently played games, one page each, turning like the News widget. */
function RecentGames({ games, selected, select, open, inside }: {
  games: Game[]; selected?: string | null; select: (id: string) => void; open: (id: string) => void; inside: boolean;
}) {
  const reduced = !!useReducedMotion();
  const [hovered, setHovered] = useState(false);
  const { shown, index, go } = useCarousel({
    items: games, keyOf: (game) => game.id, prepare: (game) => decodePicture(gamePicture(game)),
    paused: inside || hovered, reduced, initialKey: selected, onShow: (game) => select(game.id),
  });
  const game = shown ?? games[0];
  const picture = readyPicture(gamePicture(game));
  return <div className="cc-session-preview is-paged" data-cc-pages={games.length}
    onPointerEnter={() => setHovered(true)} onPointerLeave={() => setHovered(false)}>
    <span className="cc-session-backdrop" aria-hidden="true">
      <AnimatePresence initial={false} custom={{ covered: !!picture }}>
        <CarouselPicture key={game.id} src={picture} reduced={reduced} />
      </AnimatePresence>
    </span>
    <div className="cc-session-captions">
      <AnimatePresence initial={false}>
        <motion.div key={game.id} className="cc-session-caption" {...carouselMotion(reduced)}>
          <b>{game.name}</b>
          <div className="cc-session-summary">
            <time aria-label={t("Playtime")}>{playtime(game.playtimeMinutes)}</time>
            <span>{lastPlayed(game.lastPlayed)}</span>
          </div>
        </motion.div>
      </AnimatePresence>
    </div>
    <div className="cc-news-pages">
      {games.map((item, i) => <button key={item.id} type="button" tabIndex={inside ? 0 : -1}
        data-cc-widget-control={inside ? "recent:" + item.id : undefined}
        aria-label={item.name} aria-current={i === index ? "true" : undefined}
        onFocus={() => go(i)} onClick={() => open(item.id)} />)}
    </div>
  </div>;
}

export function GameSessionPage({ back, leave, priority, selected }: {
  back: () => void; leave: (action: () => void, restore?: boolean) => void; priority: number; selected?: string | null;
}) {
  const session = useActiveSession();
  const recent = useRecentGames(!session);
  const game = session?.game ?? recent.find(item => item.id === selected) ?? recent[0];
  return game ? <SessionDetails key={game.id} game={game} back={back} priority={priority} onXboxSignIn={() => leave(() => openSignIn("xbox"), false)} />
    : <EmptySession back={back} priority={priority} />;
}

function EmptySession({ back, priority }: { back: () => void; priority: number }) {
  const active = useIsPresent();
  useInput((action) => action === "b" ? back() : action === "home" ? false : "silent", priority, active);
  useHints([["b", "Back"]], priority, active);
  return <section className="cc-session-page cc-session-empty" aria-label={t("Your game")}><h2>{t("Your game sessions")}</h2><p>{t("No recently played games")}</p></section>;
}

function SessionDetails({ game, back, priority, onXboxSignIn }: {
  game: Game; back: () => void; priority: number; onXboxSignIn: () => void;
}) {
  const achievements = useSessionAchievements(game, true);
  return <AchievementList game={game} list={achievements.list} priority={priority} catalogOnly={achievements.catalogOnly}
    error={achievements.supported ? achievements.error : t("Achievements unavailable")}
    onChanged={achievements.refresh} onClose={back} onXboxSignIn={onXboxSignIn} />;
}
