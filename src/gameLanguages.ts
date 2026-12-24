/**
 * An installed game's language and DLC, as its Properties and its details page offer them.
 *
 * One list and one command for every store (game_language.rs): GOG and Steam download the other
 * language in the RS menu like an update, Epic takes it at the next start. The answer is asked
 * when the game's menu or page opens and kept per game, so Properties shows the dropdown at once
 * instead of adding it a moment later.
 */
import { invoke } from "@tauri-apps/api/core";
import { useEffect, useSyncExternalStore } from "react";
import { api, isTauri } from "./api";
import { locale } from "./i18n";
import { mockGameDlcs } from "./mock";
import type { Game } from "./types";

export type GameLanguageOption = { id: string; code: string };
export type GameLanguages = { current: string; options: GameLanguageOption[] };
/** One DLC of an installed game. `owned` is null while the Microsoft Store hasn't answered yet;
 *  Steam, Epic and Xbox ones carry their art. */
export type GameDlc = { id: string; title: string; owned: boolean | null; installed: boolean; storeUrl?: string | null; art?: string | null };

type Kept<T> = { stamp: string; value: T };
const LANGUAGES_KEY = "aster.gameLanguages";
const DLC_KEY = "aster.gogDlcs";

function load<T>(key: string): Map<string, Kept<T>> {
  try {
    const raw = JSON.parse(localStorage.getItem(key) ?? "{}") as Record<string, Kept<T>>;
    return new Map(Object.entries(raw));
  } catch { return new Map(); }
}
function save<T>(key: string, map: Map<string, Kept<T>>) {
  try { localStorage.setItem(key, JSON.stringify(Object.fromEntries(map))); } catch { /* full or unavailable: kept for this session */ }
}

const languages = load<GameLanguages | null>(LANGUAGES_KEY);
const dlcs = load<GameDlc[]>(DLC_KEY);
const asking = new Map<string, Promise<unknown>>();
const listeners = new Set<() => void>();
const changed = () => listeners.forEach((listener) => listener());
const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };

/** A moved or reinstalled game is asked again. */
const stamp = (game: Game) => `${game.installDir ?? ""}|${game.managedInstall ? 1 : 0}`;

/** Games whose store can change the language after the install. */
export function offersLanguages(game: Game) {
  return game.installed && game.kind !== "app" && (game.source === "steam" || (game.managedInstall === true && (game.source === "gog" || game.source === "epic")));
}
/** GOG and Epic games Aster installed, and every installed Steam or Xbox game: Steam and Windows
 *  themselves say which of their DLC are on the PC. */
export const offersDlc = (game: Game) => game.installed && game.kind !== "app" &&
  ((game.managedInstall === true && (game.source === "gog" || game.source === "epic")) || game.source === "steam" || game.source === "xbox");

function ask<T>(key: string, kept: Map<string, Kept<T>>, store: string, game: Game, request: () => Promise<T>) {
  const id = `${store}:${game.id}`;
  if (asking.has(id)) return;
  const now = stamp(game);
  const job = request().then((value) => {
    const previous = kept.get(game.id);
    if (previous?.stamp === now && JSON.stringify(previous.value) === JSON.stringify(value)) return;
    kept.set(game.id, { stamp: now, value });
    save(key, kept);
    changed();
  }, () => { /* the kept answer stays; the next opening asks again */ }).finally(() => asking.delete(id));
  asking.set(id, job);
}

function requestDlcs(game: Game): Promise<GameDlc[]> {
  if (game.source === "steam") return invoke<GameDlc[]>("steam_dlcs", { id: game.id });
  if (game.source === "epic") return invoke<GameDlc[]>("epic_dlcs", { id: game.id, locale: locale() });
  if (game.source !== "xbox") return invoke<GameDlc[]>("gog_dlcs", { id: game.id, locale: locale() });
  watchXboxAnswers();
  xboxAsked.set(game.id, game);
  // What the Store said last time stands until it answers again.
  return invoke<GameDlc[]>("xbox_dlcs", { id: game.id, locale: locale() }).then((list) => {
    const before = new Map((kept(dlcs, game) ?? []).map((dlc) => [dlc.id, dlc]));
    return list.map((dlc) => {
      const last = dlc.owned === null ? before.get(dlc.id) : undefined;
      return last ? { ...dlc, owned: last.owned, installed: last.installed } : dlc;
    });
  });
}

/** The Microsoft Store answers about the account after the list: the list is then asked again. */
const xboxAsked = new Map<string, Game>();
let watchingXbox = false;
function watchXboxAnswers() {
  if (watchingXbox) return;
  watchingXbox = true;
  api.on("game-dlcs", (id) => {
    const game = xboxAsked.get(String(id));
    // An answer that beats the list itself waits for it.
    if (game) void Promise.resolve(asking.get(`dlc:${game.id}`)).then(() => ask(DLC_KEY, dlcs, "dlc", game, () => requestDlcs(game)));
  });
}

/** Asks for the game's languages and DLC now, keeping the last answer meanwhile. */
export function prefetchGameExtras(game: Game | null | undefined) {
  if (!game) return;
  if (!isTauri) {
    // In a browser the stand-in backend's DLC show, so the list can be looked at.
    if (offersDlc(game) && mockGameDlcs[game.id]) ask(DLC_KEY, dlcs, "dlc", game, async () => mockGameDlcs[game.id]);
    return;
  }
  if (offersLanguages(game)) ask(LANGUAGES_KEY, languages, "languages", game, () => invoke<GameLanguages | null>("game_languages", { id: game.id }));
  if (offersDlc(game)) ask(DLC_KEY, dlcs, "dlc", game, () => requestDlcs(game));
}

function kept<T>(map: Map<string, Kept<T>>, game: Game | null | undefined): T | undefined {
  if (!game) return undefined;
  const entry = map.get(game.id);
  return entry && entry.stamp === stamp(game) ? entry.value : undefined;
}

/** The game's language choices: undefined until known, null when there is nothing to choose. */
export function useGameLanguages(game: Game | null | undefined, enabled = true): GameLanguages | null | undefined {
  const known = game && enabled && offersLanguages(game);
  useEffect(() => { if (known) prefetchGameExtras(game); }, [known, game?.id, game?.installDir]); // eslint-disable-line react-hooks/exhaustive-deps
  return useSyncExternalStore(subscribe, () => known ? kept(languages, game) : null);
}

/** The DLC its store lists for an installed game; empty until known or when it has none. */
const NONE: GameDlc[] = [];
export function useGameDlcs(game: Game | null | undefined): GameDlc[] {
  const known = !!game && offersDlc(game);
  useEffect(() => { if (known) prefetchGameExtras(game); }, [known, game?.id, game?.installDir]); // eslint-disable-line react-hooks/exhaustive-deps
  return useSyncExternalStore(subscribe, () => known ? kept(dlcs, game) ?? NONE : NONE);
}

/** Chooses another language: shown at once, put back if the store refuses. */
export async function setGameLanguage(game: Game, language: string) {
  const entry = languages.get(game.id);
  const previous = entry?.value;
  if (!previous || previous.current === language) return;
  languages.set(game.id, { ...entry, value: { ...previous, current: language } });
  changed();
  try {
    await invoke("set_game_language", { id: game.id, language });
    save(LANGUAGES_KEY, languages);
  } catch (error) {
    languages.set(game.id, { ...entry, value: previous });
    changed();
    throw error;
  }
}

/** Installs the DLC the account owns and the installed copy lacks, all at once, through the update
 *  queue in the RS menu. */
export async function installGameDlc(game: Game, list: GameDlc[]) {
  // The list is asked again the next time the page opens, and then says «Installed».
  if (game.source === "steam" || game.source === "epic" || game.source === "xbox") {
    await invoke(`${game.source}_install_dlc`, { id: game.id, dlcs: list.filter((dlc) => dlc.owned && !dlc.installed).map((dlc) => dlc.id) });
    return;
  }
  await invoke("gog_install_dlc", { id: game.id });
}

/** A language code as the player reads it, in the interface's language: the region only when two
 *  choices share a language ("Español (España)" beside "Español (México)"). */
export function languageNames(codes: string[]) {
  const names = (() => { try { return new Intl.DisplayNames([locale()], { type: "language" }); } catch { return null; } })();
  const primary = (code: string) => code.split(/[-_]/)[0].toLowerCase();
  return (code: string) => {
    const shared = codes.filter((other) => primary(other) === primary(code)).length > 1;
    let name = code;
    try { name = names?.of(shared ? code.replace("_", "-") : primary(code)) ?? code; } catch { /* not a language code: shown as it is */ }
    return name.charAt(0).toLocaleUpperCase(locale()) + name.slice(1);
  };
}
