import { useServiceLinks } from "./serviceLinks";
import { publicJson, stremioResource } from "./asterApi";
import { stremioMock } from "./stremioMockGate";

export type MediaType = "movie" | "series" | string;
export type Catalog = { id: string; type: MediaType; name?: string; extra?: { name: string; isRequired?: boolean; options?: string[] }[] };
export type CatalogFacet = { name: "genre" | "category"; value: string };
export type Manifest = { id: string; name: string; description?: string; types?: string[]; catalogs?: Catalog[]; resources?: unknown[] };
export type Video = { id: string; name?: string; title?: string; season?: number; episode?: number; number?: number; thumbnail?: string; overview?: string; description?: string; released?: string; runtime?: string | number };
type Credits = string | (string | { name?: string })[];
export type Meta = { id: string; type: MediaType; name: string; poster?: string; background?: string; logo?: string; description?: string; releaseInfo?: string; released?: string; year?: number | string; runtime?: string; imdbRating?: string; genres?: string[]; director?: Credits; cast?: Credits; videos?: Video[]; defaultVideoId?: string; trailers?: { source?: string; type?: string }[]; trailerStreams?: { ytId?: string; title?: string }[] };
export type Stream = { name?: string; title?: string; description?: string; url?: string; externalUrl?: string; ytId?: string; infoHash?: string; fileIdx?: number; sources?: string[]; subtitles?: Subtitle[]; provider?: string; seeders?: number | string; seeds?: number | string; behaviorHints?: { seeders?: number | string; seeds?: number | string } };
export type Subtitle = { id?: string; url: string; lang: string };

export const CINEMETA = "https://v3-cinemeta.strem.io/manifest.json";

export function manifestUrl(input: string) {
  const url = new URL(input.trim().replace(/^stremio:\/\//i, "https://"));
  if (url.protocol !== "https:" || url.username || url.password) throw new Error("Use a valid HTTPS URL");
  if (!url.pathname.endsWith("/manifest.json")) url.pathname = url.pathname.replace(/\/?$/, "/manifest.json");
  url.hash = "";
  return url.toString();
}

function resourceUrl(manifest: string, resource: string, type: string, id: string, extra?: string) {
  const url = new URL(manifest);
  url.pathname = url.pathname.replace(/manifest\.json$/, `${resource}/${encodeURIComponent(type)}/${encodeURIComponent(id)}${extra ? "/" + extra : ""}.json`);
  return url.toString();
}

type Resource = "catalog" | "meta" | "stream" | "subtitles";

function readResource<T>(url: string, resource: Resource, type: string, id: string, extra?: string) {
  if (stremioMock) return stremioMock.then((mock) => mock.mockStremioResource<T>(url, resource, type, id, extra));
  return url.startsWith("account:")
    ? stremioResource<T>(url, resource, type, id, extra)
    : publicJson<T>(resourceUrl(url, resource, type, id, extra));
}

function checkedManifest(manifest: Manifest) {
  if (typeof manifest?.id !== "string" || !manifest.id.trim() || typeof manifest.name !== "string" || !manifest.name.trim()) {
    throw new Error("Invalid add-on manifest");
  }
  const catalogs = Array.isArray(manifest.catalogs) ? manifest.catalogs
    .filter((catalog) => typeof catalog?.id === "string" && !!catalog.id && typeof catalog.type === "string" && !!catalog.type)
    .map((catalog) => ({ ...catalog, extra: Array.isArray(catalog.extra)
      ? catalog.extra.filter((extra) => typeof extra?.name === "string").map((entry) => ({ ...entry,
        options: Array.isArray(entry.options) ? [...new Set(entry.options.filter((option) => typeof option === "string" && !!option.trim()))] : undefined,
      })) : undefined })) : [];
  return { ...manifest, catalogs, resources: Array.isArray(manifest.resources) ? manifest.resources : undefined };
}

type CachedResource<T> = { promise: Promise<T>; expires: number; value?: T };
const manifests = new Map<string, CachedResource<Manifest>>();
const catalogs = new Map<string, CachedResource<CatalogPage>>();
const metadata = new Map<string, CachedResource<Meta | undefined>>();

export type CatalogPage = { items: Meta[]; nextOffset: number | null };

function fresh<T>(cache: Map<string, CachedResource<T>>, key: string) {
  const found = cache.get(key);
  if (!found || found.expires > Date.now()) return found;
  cache.delete(key);
}

function cacheResource<T>(cache: Map<string, CachedResource<T>>, key: string, milliseconds: number, load: () => Promise<T>) {
  const existing = fresh(cache, key);
  if (existing) return existing.promise;
  const item: CachedResource<T> = {
    expires: Date.now() + milliseconds,
    promise: load().then((value) => {
      item.value = value;
      return value;
    }, (error) => {
      if (cache.get(key) === item) cache.delete(key);
      throw error;
    }),
  };
  if (cache.size >= 96) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(key, item);
  return item.promise;
}

function catalogKey(url: string, catalog: Catalog, extra: string) {
  return JSON.stringify([url, catalog.type, catalog.id, extra]);
}

export function cachedPublicCatalog(url: string, catalog: Catalog, facet?: CatalogFacet) {
  return url.startsWith("account:") ? undefined : fresh(catalogs, catalogKey(url, catalog, catalogExtras(catalog, "", 0, facet)))?.value;
}

export function cachedPublicManifest(url: string) {
  return url.startsWith("account:") ? undefined : fresh(manifests, url)?.value;
}

export function getManifest(url: string) {
  if (url.startsWith("account:")) return stremioResource<Manifest>(url, "manifest").then(checkedManifest);
  const mock = stremioMock;
  if (mock) return cacheResource(manifests, url, 5 * 60_000, () => mock.then((sample) => sample.mockStremioManifest(url)).then(checkedManifest));
  return cacheResource(manifests, url, 5 * 60_000, () => publicJson<Manifest>(url).then(checkedManifest));
}

function catalogExtras(catalog: Catalog, search: string, offset: number, facet?: CatalogFacet) {
  const extra = new URLSearchParams();
  if (search) extra.set("search", search);
  if (offset) extra.set("skip", String(offset));
  if (facet && catalog.extra?.some((entry) => entry.name === facet.name && entry.options?.includes(facet.value))) extra.set(facet.name, facet.value);
  return extra.toString();
}

export function getCatalogPage(url: string, catalog: Catalog, offset = 0, facet?: CatalogFacet, search = "") {
  const query = catalogExtras(catalog, search, offset, facet);
  const load = async () => {
    const response = await readResource<{ metas?: Meta[] }>(url, "catalog", catalog.type, catalog.id, query);
    const raw = Array.isArray(response?.metas) ? response.metas : [];
    return {
      items: raw.filter((item) => item?.id && item?.name),
      nextOffset: raw.length && catalog.extra?.some(({ name }) => name === "skip") ? offset + raw.length : null,
    };
  };
  // Account handles belong to the current native session. The browser only obtains
  // those handles from the current account's add-on list and never uses them to seed Home.
  return search ? load() : cacheResource(catalogs, catalogKey(url, catalog, query), 90_000, load);
}

export async function getCatalog(url: string, catalog: Catalog, search = "") {
  return (await getCatalogPage(url, catalog, 0, undefined, search)).items;
}

export type TitleMetadataResult = { meta: Meta; logoAbsent: boolean };

const titleMetadataKey = (url: string, meta: Meta) => JSON.stringify([url, meta.type, meta.id]);

function mergeTitleMetadata(meta: Meta, result?: Meta): TitleMetadataResult {
  const merged = { ...meta, ...result, logo: safeMediaUrl(result?.logo) ?? safeMediaUrl(meta.logo) ?? undefined };
  if (Array.isArray(merged.videos)) {
    merged.videos = merged.videos.map((video) => ({ ...video, title: video.name?.trim() || video.title?.trim() }));
  }
  const emptyLogo = (value: unknown) => value == null || typeof value === "string" && !value.trim();
  // Only a matching title response can confirm absence. A catalog, an empty reply or an
  // unavailable image doesn't say whether there is a logo.
  const logoAbsent = !!result && result.id === meta.id && result.type === meta.type
    && typeof result.name === "string" && !!result.name.trim()
    && emptyLogo(result.logo) && emptyLogo(meta.logo);
  return { meta: merged, logoAbsent };
}

export function cachedTitleMetadata(url: string, meta: Meta) {
  const result = fresh(metadata, titleMetadataKey(url, meta))?.value;
  return result ? mergeTitleMetadata(meta, result) : undefined;
}

export async function getTitleMetadata(url: string, meta: Meta, refresh = false) {
  const load = () => readResource<{ meta?: Meta }>(url, "meta", meta.type, meta.id).then((response) => response?.meta);
  // Private add-on handles are unique within the native session and are replaced on account change.
  const result = refresh ? await load()
    : await cacheResource(metadata, titleMetadataKey(url, meta), 5 * 60_000, load);
  return mergeTitleMetadata(meta, result);
}

export async function getMeta(url: string, meta: Meta, refresh = false) {
  return (await getTitleMetadata(url, meta, refresh)).meta;
}

type Addon = { url: string; manifest: Manifest };

function supports(addon: Addon, resource: string, type: string, id: string) {
  return addon.manifest.resources?.some((item) => {
    if (item === resource) return !addon.manifest.types || addon.manifest.types.includes(type);
    if (!item || typeof item !== "object") return false;
    const data = item as { name?: string; types?: string[]; idPrefixes?: string[] };
    return data.name === resource && (!data.types || data.types.includes(type)) && (!data.idPrefixes || data.idPrefixes.some((prefix) => id.startsWith(prefix)));
  });
}

/** `onPartial` receives what has arrived so far as each add-on answers, later answers after
 *  earlier ones: the list doesn't wait for the slowest add-on and never moves what is shown. */
export async function getStreams(addons: Addon[], type: string, id: string, onPartial?: (streams: Stream[]) => void) {
  const arrived: Stream[] = [];
  const calls = addons.filter((addon) => supports(addon, "stream", type, id)).map(async (addon) => {
    const response = await readResource<{ streams?: Stream[] }>(addon.url, "stream", type, id);
    const streams = Array.isArray(response?.streams) ? response.streams.filter(Boolean).map((stream) => ({ ...stream, provider: addon.manifest.name })) : [];
    arrived.push(...streams);
    if (streams.length) onPartial?.([...arrived]);
    return streams;
  });
  const results = await Promise.allSettled(calls);
  if (results.length && results.every((result) => result.status === "rejected")) {
    throw new Error("Could not load playback sources");
  }
  return onPartial ? arrived : results.flatMap((result) => result.status === "fulfilled" ? result.value : []);
}

export async function getSubtitles(addons: Addon[], type: string, id: string) {
  const results = await Promise.allSettled(addons.filter((addon) => supports(addon, "subtitles", type, id)).map((addon) =>
    readResource<{ subtitles?: Subtitle[] }>(addon.url, "subtitles", type, id)));
  return results.flatMap((result) => result.status === "fulfilled" && Array.isArray(result.value?.subtitles) ? result.value.subtitles : []);
}

export function safeMediaUrl(value: string | undefined) {
  try {
    if (!value) return null;
    const url = new URL(value);
    return url.protocol === "https:" && !url.username && !url.password ? url.toString() : null;
  } catch {
    return null;
  }
}

/** Artwork kinds whose provider routes come in several sizes. */
export type ArtworkKind = "poster" | "background";
// Widths in pixels behind each public size route: metahub serves posters at 300, 500 and 780 px and
// backgrounds at 480 and 1920 px (medium and large are the same picture); TMDB names its widths in the path.
const metahubSizes: Record<ArtworkKind, [string, number][]> = {
  poster: [["small", 300], ["medium", 500], ["large", 780]],
  background: [["small", 480], ["medium", 1920]],
};
const tmdbSizes: Record<ArtworkKind, number[]> = { poster: [342, 500, 780], background: [780, 1280] };

/** The address of the smallest size, among the public routes of metahub and TMDB, that covers `pixels`
 *  device pixels of width, the largest one when none does. A picture already sharper is kept: the size
 *  only ever goes up. Other add-ons' artwork, signed URLs and query strings are returned unchanged. */
export function stremioArtwork(value: string | undefined | null, kind: ArtworkKind, pixels: number) {
  const url = safeMediaUrl(value ?? undefined);
  if (!url) return null;
  const parsed = new URL(url);
  if (parsed.search || parsed.hash) return url;
  if (parsed.hostname === "images.metahub.space") {
    const match = /^\/(poster|background)\/(small|medium|large)\//.exec(parsed.pathname);
    if (!match || match[1] !== kind) return url;
    const sizes = metahubSizes[kind];
    const current = sizes.find(([name]) => name === match[2])?.[1] ?? sizes[sizes.length - 1][1];
    const wanted = sizes.find(([, width]) => width >= pixels) ?? sizes[sizes.length - 1];
    if (wanted[1] <= current) return url;
    parsed.pathname = parsed.pathname.replace(`/${kind}/${match[2]}/`, `/${kind}/${wanted[0]}/`);
    return parsed.toString();
  }
  if (parsed.hostname === "image.tmdb.org") {
    const match = /^\/t\/p\/(w(\d+)|original)\//.exec(parsed.pathname);
    if (!match || match[1] === "original") return url;
    const sizes = tmdbSizes[kind];
    const wanted = sizes.find((width) => width >= pixels) ?? sizes[sizes.length - 1];
    if (wanted <= Number(match[2])) return url;
    parsed.pathname = parsed.pathname.replace(`/t/p/${match[1]}/`, `/t/p/w${wanted}/`);
    return parsed.toString();
  }
  return url;
}

function resumeKey(id: string) {
  return `aster.cinema.resume.${useServiceLinks.getState().stremioProfile ?? "guest"}.${id}`;
}
export function resumeTime(id: string): number {
  try { return Math.max(0, Number(localStorage.getItem(resumeKey(id))) || 0); } catch { return 0; }
}

function saveResumeKey(key: string, position: number, duration: number) {
  if (!Number.isFinite(position) || !Number.isFinite(duration) || duration < 1) return;
  try {
    if (duration - position < 15 || position < 1) localStorage.removeItem(key);
    else localStorage.setItem(key, String(Math.floor(position)));
  } catch { /* Playback remains usable with storage disabled. */ }
}

export function saveResumeTime(id: string, position: number, duration: number) {
  saveResumeKey(resumeKey(id), position, duration);
}

/** Hold the playback profile's key until that request's last progress save. */
export function createResumeWriter(id: string) {
  const key = resumeKey(id);
  return (position: number, duration: number) => saveResumeKey(key, position, duration);
}
