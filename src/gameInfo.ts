import { useEffect, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { achievementSource } from "./achievementLinks";
import { api, isTauri } from "./api";
import { withDeadline } from "./deadline";
import { errorText, locale } from "./i18n";
import { gameById, isCatalog, isStoreItem, recordSteamAchievementRead, steamAchievementSession, useStore } from "./store";
import type { Achievement, Details, Game } from "./types";

/**
 * What a game's page asks for (its details: genres, scores, description…), kept for the session so
 * the Home hero and the page show the same thing. The page refreshes an older result as it opens;
 * the Home asks once per game, a moment after a game settles in the hero.
 */
const cache = new Map<string, { revision: number; details: Details | null; fetchedAt: number }>();
const asking = new Map<string, { revision: number; requestId: number; request: Promise<Details | null> }>();
const listeners = new Set<() => void>();
let version = 0;
let detailsRequestId = 0;
const DETAILS_DEADLINE_MS = 60_000;
const keyOf = (id: string) => `${id}|${locale()}`;
const currentRevision = (id: string) => useStore.getState().gameAssociationRevisions[id] ?? 0;
const editorialFields = ["description", "developers", "publishers", "releaseDate", "genres", "features", "metacritic", "userScore", "logo"] as const;
const hasDetail = (value: unknown) => value != null && (typeof value !== "string" || !!value.trim()) &&
  (!Array.isArray(value) || !!value.length);

function changed() {
  version++;
  for (const listener of listeners) listener();
}

/** Andrea, 11 Dec: the page fills in as the sources answer. While a game's page is first being put together,
 *  the backend sends what it already has ("game-details-partial"); it stands in until the full page arrives,
 *  and never over a full page already kept. */
const partials = new Map<string, { revision: number; details: Details }>();
if (isTauri) {
  void import("@tauri-apps/api/event").then(({ listen }) => listen<{ id: string; requestId?: number; page: Details }>("game-details-partial", ({ payload }) => {
    if (!payload?.id || !payload.page) return;
    const key = keyOf(payload.id);
    const revision = currentRevision(payload.id);
    const active = asking.get(key);
    if (!active || active.revision !== revision || active.requestId !== payload.requestId) return;
    const full = cache.get(key);
    if (full?.revision === revision && full.details) return;
    const previous = partials.get(key);
    const incoming = Object.fromEntries(Object.entries(payload.page).filter(([, value]) => hasDetail(value)));
    partials.set(key, { revision, details: {
      ...(previous?.revision === revision ? previous.details : {}), ...incoming,
    } as Details });
    changed();
  })).catch(() => undefined);
}

/** Undefined while never asked (or still on its way). */
export function cachedGameInfo(id: string): Details | null | undefined {
  const cached = cache.get(keyOf(id));
  const revision = currentRevision(id);
  if (cached?.revision === revision && cached.details) return cached.details;
  const partial = partials.get(keyOf(id));
  return partial?.revision === revision ? partial.details : cached?.revision === revision ? cached.details : undefined;
}

export function useCachedGameInfo(id: string | null) {
  return useSyncExternalStore(subscribe, () => id ? cachedGameInfo(id) : undefined);
}

export function fetchGameInfo(id: string, maxAgeMs = Infinity): Promise<Details | null> {
  const key = keyOf(id);
  const revision = currentRevision(id);
  const cached = cache.get(key);
  if (cached?.revision === revision && performance.now() - cached.fetchedAt < maxAgeMs) return Promise.resolve(cached.details);
  const pending = asking.get(key);
  if (pending?.revision === revision) return pending.request;
  const requestId = ++detailsRequestId;
  const settle = (result: Details | null) => {
    if (revision !== currentRevision(id)) return null;
    const previous = cache.get(key);
    const partial = partials.get(key);
    const diskOrPartial = partial?.revision === revision ? partial.details : undefined;
    const lastFull = previous?.revision === revision ? previous.details : null;
    const extras = result ? Object.fromEntries(editorialFields.flatMap((field) => {
      if (hasDetail(result[field])) return [];
      const value = diskOrPartial?.[field] ?? lastFull?.[field];
      return hasDetail(value) ? [[field, value]] : [];
    })) : undefined;
    const details = result ? { ...result, ...extras } : diskOrPartial ?? lastFull;
    cache.set(key, { revision, details, fetchedAt: performance.now() });
    partials.delete(key);
    // A catalog game's logo is looked up on first view; everything showing the game gets it.
    const logo = details?.logo ?? [];
    if (logo.length && !gameById(id)?.art.logo.length) {
      useStore.setState((s) => {
        const listed = s.storeGames[id];
        return {
          // A game added from the PC gets its logo from the page the catalogs put together for it.
          games: s.games.some((g) => g.id === id && !g.art.logo.length)
            ? s.games.map((g) => (g.id === id && !g.art.logo.length ? { ...g, art: { ...g.art, logo } } : g))
            : s.games,
          catalog: s.catalog.map((g) => (g.id === id ? { ...g, art: { ...g.art, logo } } : g)),
          storeGames: listed ? { ...s.storeGames, [id]: { ...listed, art: { ...listed.art, logo } } } : s.storeGames,
        };
      });
    }
    changed();
    return details;
  };
  // A page still being put together after a minute is settled with what has already arrived, so the
  // game is never left «being asked» for good. The late answer, if it comes, still fills the page.
  const live = api.getDetails(id, requestId);
  const request: Promise<Details | null> = withDeadline(live.then((result) => ({ result })), DETAILS_DEADLINE_MS, () => null)
    .then((answer) => {
      if (answer) return settle(answer.result);
      void live.then(settle, () => undefined);
      return settle(null);
    })
    .finally(() => { if (asking.get(key)?.request === request) asking.delete(key); });
  asking.set(key, { revision, requestId, request });
  return request;
}

/** Whether the page would ask the game's store for its achievements. */
export function canLoadAchievements(game: Game, opened = false) {
  if (isCatalog(game) || isStoreItem(game) || !achievementSource(game)) return false;
  const accounts = useStore.getState().accounts;
  return !!(opened || game.achievements || emulatedAchievements(game) ||
    (game.source === "steam" ? accounts?.steam.connected : game.source === "xbox" ? accounts?.xboxGamertag : false));
}

export function emulatedAchievements(game: Game) {
  return game.source === "custom" && !!(game.emulatorAchievements || game.emulationPlatform || game.id.startsWith("custom:emu-"));
}

export type AchievementRead = { list: Achievement[] | null; error: string | null; catalogOnly: boolean };
type EmulatedAchievementRead = { request: Promise<AchievementRead>; expires: number };
const emulatedAchievementReads = new Map<string, EmulatedAchievementRead>();
const epicAchievementReads = new Map<string, Promise<AchievementRead>>();
const epicPersonalReads = new Map<string, Promise<Achievement[]>>();
const steamAchievementReads = new Map<string, Promise<AchievementRead>>();

/** A Steam game's last list kept on this PC, to show at once while Steam is asked again. Never a
 *  confirmed reading: it doesn't change the game's counts. */
export function readSavedAchievements(id: string, source: Game["source"]): Promise<Achievement[] | null> {
  if (source !== "steam") return Promise.resolve(null);
  return api.getCachedAchievements(id).then((list) => list?.length ? list : null, () => null);
}

export function readAchievementList(id: string, source: Game["source"], allowPublicCatalog: boolean, refresh = false): Promise<AchievementRead> {
  const game = gameById(id);
  if (game && emulatedAchievements(game)) {
    const key = `${keyOf(id)}|${currentRevision(id)}`;
    const cached = emulatedAchievementReads.get(key);
    if (cached && (cached.expires === Infinity || (!refresh && cached.expires > Date.now()))) return cached.request;
    for (const [k, item] of emulatedAchievementReads) {
      if (item.expires <= Date.now()) emulatedAchievementReads.delete(k);
    }
    const item = { expires: Infinity, request: loadAchievementList(id, api.getAchievements(id), false) };
    void item.request.then((result) => { item.expires = Date.now() + (result.error ? 15_000 : 60_000); });
    emulatedAchievementReads.set(key, item);
    return item.request;
  }
  if (source === "steam") {
    // The Home hero, the page and the Guide can ask for one game together: one read answers them all.
    const active = steamAchievementReads.get(id);
    if (active) return active;
    const request: Promise<AchievementRead> = loadAchievementList(id, api.getAchievements(id), false)
      .finally(() => { if (steamAchievementReads.get(id) === request) steamAchievementReads.delete(id); });
    steamAchievementReads.set(id, request);
    return request;
  }
  if (source !== "epic") return loadAchievementList(id, api.getAchievements(id), false);
  const key = `${id}|${allowPublicCatalog}`;
  const active = epicAchievementReads.get(key);
  if (active) return active;
  let personal = epicPersonalReads.get(id);
  if (!personal) {
    personal = api.getAchievements(id).finally(() => epicPersonalReads.delete(id));
    epicPersonalReads.set(id, personal);
  }
  const request = loadAchievementList(id, personal, allowPublicCatalog).finally(() => epicAchievementReads.delete(key));
  epicAchievementReads.set(key, request);
  return request;
}

async function loadAchievementList(id: string, personal: Promise<Achievement[]>, allowPublicCatalog: boolean): Promise<AchievementRead> {
  try {
    return { list: await personal, error: null, catalogOnly: false };
  } catch (reason) {
    const error = errorText(reason);
    if (allowPublicCatalog && isTauri) {
      const list = await invoke<Achievement[]>("get_epic_achievement_catalog", { id }).catch(() => null);
      if (list?.length) return { list, error, catalogOnly: true };
    }
    return { list: null, error, catalogOnly: false };
  }
}

/** Only confirmed personal readings can replace an existing achievement total. */
export function rememberAchievements(id: string, list: Achievement[]) {
  if (!list.length) return;
  const unlocked = list.filter((achievement) => achievement.unlocked).length;
  const progress = { unlocked, total: list.length, percent: Math.round(100 * unlocked / list.length) };
  useStore.setState((state) => ({
    games: state.games.map((item) => {
      if (item.id !== id) return item;
      if (item.source === "steam") recordSteamAchievementRead(id);
      if (!item.achievements?.total) return { ...item, achievements: progress };
      if (item.source !== "steam" && item.source !== "epic" && !emulatedAchievements(item)) return item;
      return item.achievements.unlocked === unlocked && item.achievements.total === list.length
        ? item : { ...item, achievements: progress };
    }),
  }));
}

const achievementsAsked = new Set<string>();
let steamRequests: { session: number; asked: Set<string> } | undefined;

function askedFor(session: number | undefined) {
  if (session === undefined) return achievementsAsked;
  if (steamRequests?.session !== session) steamRequests = { session, asked: new Set() };
  return steamRequests.asked;
}

/**
 * The hero's game, once it has stayed there a moment: its details and its achievements are asked
 * for in the background, once per game, so a game run past on the shelf asks nothing.
 */
export function useHeroGameInfo(game: Game, enabled = true): Details | null | undefined {
  const id = game.id;
  const steamSession = useStore(() => game.source === "steam" ? steamAchievementSession() : undefined);
  const revision = useStore((state) => state.gameAssociationRevisions[id] ?? 0);
  useSyncExternalStore(subscribe, () => version);
  useEffect(() => {
    if (!enabled || (steamSession !== undefined && steamSession !== steamAchievementSession())) return;
    const needsInfo = cachedGameInfo(id) === undefined;
    const emulated = emulatedAchievements(game);
    const asked = askedFor(steamSession);
    const needsAchievements = (emulated || !asked.has(id)) && canLoadAchievements(game);
    if (!needsInfo && !needsAchievements) return;
    let idle = 0;
    const timer = window.setTimeout(() => {
      const run = () => {
        if (needsInfo) void fetchGameInfo(id).catch(() => {});
        if (steamSession !== undefined && steamSession !== steamAchievementSession()) return;
        if (needsAchievements && (emulated || !asked.has(id))) {
          asked.add(id);
          void readAchievementList(id, game.source, false).then((result) => {
            if (steamSession !== undefined && steamSession !== steamAchievementSession()) return;
            if (revision === currentRevision(id) && result.list && !result.catalogOnly) rememberAchievements(id, result.list);
          });
        }
      };
      idle = window.requestIdleCallback ? window.requestIdleCallback(run, { timeout: 1200 }) : (run(), 0);
    }, 650);
    return () => {
      window.clearTimeout(timer);
      if (idle) window.cancelIdleCallback?.(idle);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, enabled, revision, steamSession]);
  return cachedGameInfo(id);
}

/** The page asked for them itself. */
export function markAchievementsAsked(id: string, steamSession?: number) {
  if (steamSession === undefined || steamSession === steamAchievementSession()) askedFor(steamSession).add(id);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}
