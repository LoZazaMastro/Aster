export type MusicCatalogProvider = "spotify" | "youtubeMusic";
type CatalogEntry = { at: number; value: unknown };
type Catalog = Record<string, CatalogEntry>;
const pending = new Map<string, Promise<unknown>>();
const generations = { spotify: 0, youtubeMusic: 0 };
const TTL = 15 * 60_000;
const cacheKey = (provider: MusicCatalogProvider) => "aster.music.catalog.v1." + provider;
const preferenceKey = (provider: MusicCatalogProvider) => "aster.music.cache.enabled." + provider;

export function providerCatalogCacheEnabled(provider: MusicCatalogProvider) {
  try { return localStorage.getItem(preferenceKey(provider)) !== "false"; }
  catch { return false; }
}

export function clearProviderCatalogCache(provider: MusicCatalogProvider) {
  generations[provider]++;
  for (const key of pending.keys()) if (key.startsWith(provider + ":")) pending.delete(key);
  try {
    localStorage.removeItem(cacheKey(provider));
    // The Spotify tab's pages from the previous session go with the account.
    localStorage.removeItem("aster.music.session.v1." + provider);
    localStorage.removeItem("aster.music.cardart.v1." + provider);
    localStorage.removeItem("aster.music.pageartists.v1." + provider);
  } catch { /* Storage is unavailable. */ }
  sessionCleared.forEach((listener) => listener(provider));
}
const sessionCleared = new Set<(provider: MusicCatalogProvider) => void>();
/** Lets a module that keeps pages in memory drop them with the stored ones. */
export function onProviderCatalogCleared(listener: (provider: MusicCatalogProvider) => void) {
  sessionCleared.add(listener);
  return () => { sessionCleared.delete(listener); };
}

export function setProviderCatalogCacheEnabled(provider: MusicCatalogProvider, enabled: boolean) {
  try { localStorage.setItem(preferenceKey(provider), String(enabled)); } catch {}
  if (!enabled) clearProviderCatalogCache(provider);
}

function entries(provider: MusicCatalogProvider): Catalog {
  try {
    const data: unknown = JSON.parse(localStorage.getItem(cacheKey(provider)) || "{}");
    if (data && typeof data === "object" && !Array.isArray(data)) return data as Catalog;
  } catch {}
  return {};
}

/** `keep` decides whether an answer is stored: an incomplete one is shown but asked again. */
export function catalogRequest<T>(provider: MusicCatalogProvider, key: string, load: () => Promise<T>, keep: (value: T) => boolean = () => true): Promise<T> {
  if (!providerCatalogCacheEnabled(provider)) return load();
  const id = provider + ":" + key;
  const entry = entries(provider)[key];
  if (entry && Date.now() - entry.at < TTL) return Promise.resolve(entry.value as T);
  const running = pending.get(id);
  if (running) return running as Promise<T>;
  const generation = generations[provider];
  const request = load().then(value => {
    if (generation === generations[provider] && providerCatalogCacheEnabled(provider) && keep(value)) {
      const at = Date.now();
      const data = Object.entries(entries(provider)).filter(([k, v]) => k !== key && v && at - v.at < TTL)
        .sort((a, b) => b[1].at - a[1].at).slice(0, 23);
      // A page larger than the whole budget (a very long saved list) is not stored here: it
      // would otherwise push out every other page and then itself.
      if (JSON.stringify(value).length < 512_000) data.unshift([key, { at, value }]);
      // At most 1 MiB per service, with eviction of the oldest pages.
      let json = JSON.stringify(Object.fromEntries(data));
      while (json.length > 512_000 && data.length) {
        data.pop();
        json = JSON.stringify(Object.fromEntries(data));
      }
      try { localStorage.setItem(cacheKey(provider), json); } catch {}
    }
    return value;
  }).finally(() => { if (pending.get(id) === request) pending.delete(id); });
  pending.set(id, request);
  return request;
}

/** Bytes kept on this PC for a service's catalog: pages, artist headers and the last session. */
export function providerCatalogCacheBytes(provider: MusicCatalogProvider) {
  let total = 0;
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (!key?.startsWith("aster.music.") || key.startsWith("aster.music.cache.enabled.")) continue;
      if (!key.endsWith("." + provider)) continue;
      // UTF-16 in storage: two bytes per character.
      total += (key.length + (localStorage.getItem(key)?.length ?? 0)) * 2;
    }
  } catch { /* Storage is unavailable. */ }
  return total;
}
