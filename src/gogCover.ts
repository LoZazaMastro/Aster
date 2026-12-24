import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState, type RefObject } from "react";
import { isTauri } from "./api";
import { artEdge, isDecoded, loadImage, thumbSrc } from "./artLoader";
import type { Game } from "./types";

const STORAGE_KEY = "aster.gog.box-art.v1";
const LIMIT = 4096;
const DAY = 86_400_000;
const GOG_IMAGE = /^https:\/\/images(?:-[1-4])?\.gog-statics\.com\/[a-f\d]{32,64}\.(?:jpg|jpeg|webp|png)$/i;
const GOG_BANNER = /^https:\/\/images(?:-[1-4])?\.gog-statics\.com\/[a-f\d]{32,64}_392\.jpg$/i;
const PRODUCT_ID = /^\d{1,20}$/;
type Entry = { url: string | null; until: number };

// Only a confirmed GOG boxArtImage may be upgraded. The account banner
// has a different hash. Keeping the original also preserves offline covers.
export function gogPortraitSources(url: string) {
  if (!GOG_IMAGE.test(url) || !/\.jpg$/i.test(url)) return [url];
  return [url.slice(0, -4) + "_glx_vertical_cover" + url.slice(-4), url];
}

let cache: Map<string, Entry> | undefined;
let saveTimer = 0;
const listeners = new Map<string, Set<(url?: string) => void>>();
const fetching = new Set<string>();
/** Andrea, 14 Dec: the whole GOG shelf is looked up in the background, two at a time, behind the tiles in
 *  view, so that scrolling fast finds the vertical covers already known. */
const background = new Set<string>();

export const isUninstalledGog = (game: Game) => game.source === "gog" && !game.installed;

function savedCovers() {
  if (cache) return cache;
  cache = new Map();
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "[]");
    if (!Array.isArray(stored)) return cache;
    for (const [id, entry] of stored.filter(Array.isArray).slice(-LIMIT)) {
      if (typeof id === "string" && PRODUCT_ID.test(id) && typeof entry?.url === "string" && GOG_IMAGE.test(entry.url)
        && Number.isFinite(entry.until)) cache.set(id, entry);
    }
  } catch { /* The in-memory cache still works. */ }
  return cache;
}

function remember(id: string, entry: Entry) {
  const entries = savedCovers();
  const hadCover = !!entries.get(id)?.url;
  entries.delete(id);
  entries.set(id, entry);
  if (entries.size > LIMIT) entries.delete(entries.keys().next().value!);
  if (!entry.url && !hadCover) return;
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    try { localStorage.setItem(STORAGE_KEY, JSON.stringify([...entries].filter(([, value]) => value.url))); }
    catch { /* Storage is optional. */ }
  }, 750);
}

function loadVisibleCovers() {
  for (const id of [...listeners.keys(), ...background]) {
    if (fetching.size >= 2) return;
    const previous = savedCovers().get(id);
    if (fetching.has(id) || (previous && previous.until > Date.now())) { background.delete(id); continue; }
    fetching.add(id);
    void invoke<string | null>("gog_portrait", { productId: id }).then((result) => {
      const url = result && GOG_IMAGE.test(result) ? result : null;
      remember(id, { url, until: Date.now() + (url ? 30 : 1) * DAY });
      listeners.get(id)?.forEach(listener => listener(url ?? undefined));
    }, () => {
      remember(id, { url: previous?.url ?? null, until: Date.now() + 60_000 });
      listeners.get(id)?.forEach(listener => listener(previous?.url ?? undefined));
    }).finally(() => {
      fetching.delete(id);
      background.delete(id);
      loadVisibleCovers();
    });
  }
}

const observed = new WeakMap<Element, (visible: boolean) => void>();
let observer: IntersectionObserver | undefined;

function watchCover(element: Element, visibility: (visible: boolean) => void) {
  observer ??= new IntersectionObserver(entries => {
    for (const entry of entries) observed.get(entry.target)?.(entry.intersectionRatio >= 0.1);
    loadVisibleCovers();
  }, { threshold: 0.1 });
  observed.set(element, visibility);
  observer.observe(element);
  return () => { observer?.unobserve(element); observed.delete(element); };
}

// Andrea, 19 Dec: an imported (installed) GOG game kept GOG's horizontal banner too. Any GOG game whose
// cover is still that banner (or that has none) takes the vertical one; covers from other sources stay.
const portraitId = (game: Game | null | undefined) => {
  const candidate = game?.art.cover[0];
  return isTauri && game && !game.customCover && game.source === "gog" && PRODUCT_ID.test(game.sourceId)
    && (!candidate || GOG_IMAGE.test(candidate) || GOG_BANNER.test(candidate)) ? game.sourceId : undefined;
};

/** The vertical cover GOG has for a game showing its banner: its address, `null` when GOG has none, `undefined`
 *  while Aster has not asked yet. `false`: this game takes no cover from GOG's product page. */
export function knownGogPortrait(game: Game): string | null | undefined | false {
  const id = portraitId(game);
  if (!id) return false;
  const entry = savedCovers().get(id);
  return entry?.url ?? (entry && entry.until > Date.now() ? null : undefined);
}

/** Looks up, behind the tiles in view, the vertical cover of every game of the list that has none known. */
export function prefetchGogCovers(games: readonly Game[]) {
  for (const game of games) {
    const id = portraitId(game);
    const entry = id ? savedCovers().get(id) : undefined;
    if (id && !(entry && entry.until > Date.now())) background.add(id);
  }
  if (background.size) loadVisibleCovers();
}

/** Official product artwork. */
export function useGogCover(game: Game | null | undefined,
  { enabled, edge, tile }: { enabled: boolean; edge?: number; tile?: RefObject<HTMLDivElement | null> }) {
  const id = portraitId(game);
  const [cover, setCover] = useState<{ id: string; url?: string }>();
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!id || !enabled) return;
    const update = (url?: string) => setCover({ id, url });
    const visibility = (visible: boolean) => {
      setVisible(visible);
      const subscribers = listeners.get(id);
      if (visible) {
        if (subscribers) subscribers.add(update);
        else listeners.set(id, new Set([update]));
        update(savedCovers().get(id)?.url ?? undefined);
      } else {
        subscribers?.delete(update);
        if (!subscribers?.size) listeners.delete(id);
      }
    };
    if (!tile) { visibility(true); loadVisibleCovers(); }
    const unwatch = tile?.current ? watchCover(tile.current, visibility) : undefined;
    return () => { unwatch?.(); visibility(false); };
  }, [id, enabled, tile]);

  const url = id === cover?.id ? cover?.url : id ? savedCovers().get(id)?.url ?? undefined : undefined;
  const [first, original] = url ? gogPortraitSources(url) : [];
  const thumb = first ? thumbSrc(first, edge || artEdge.cover(), true) : undefined;
  const fallback = original ? thumbSrc(original, edge || artEdge.cover(), true) : undefined;
  const [ready, setReady] = useState<string>();
  useEffect(() => {
    if (!enabled || !visible || !thumb || ready === thumb || isDecoded(thumb)) return;
    let active = true;
    // Keep the banner in place until the portrait's pixels can be painted in its tile.
    void loadImage(thumb).then(image => !image && active && fallback ? loadImage(fallback) : image)
      .then(image => { if (active && image) setReady(thumb); });
    return () => { active = false; };
  }, [enabled, visible, thumb, fallback, ready]);
  return thumb && (ready === thumb || isDecoded(thumb)) ? url : undefined;
}
