import { observeMusicLink, setMusicLink } from "./serviceLinks";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { catalogRequest, clearProviderCatalogCache, onProviderCatalogCleared } from "./providerCatalogCache";
import { isTauri } from "./api";
import { publishRemoteVolume } from "./musicPlayer";
import { announceSpotifyTrack, withdrawSpotifyTrack } from "./spotifyNowPlaying";
import type { MusicOptions, MusicQueueChange, MusicQueueSnapshot } from "./musicPlayer";

export type SpotifyConnectStatus = {
  state: "idle" | "discovering" | "connecting" | "connected" | "error";
  saved: boolean;
  error?: string | null;
};

export interface SpotifyArtist {
  id: string;
  name: string;
  image?: string;
}

export interface SpotifyRecentTrack {
  uri: string;
  title: string;
  artist: string;
  artists?: SpotifyArtist[];
  album?: string | null;
  albumId?: string;
  cover?: string | null;
  discNumber?: number;
  trackNumber?: number;
  duration?: number;
  /** When the track was saved to the library (ISO 8601), for the saved tracks. */
  addedAt?: string;
}

export const spotifyWebStatus = () => isTauri ? observeMusicLink("spotifyWeb", invoke<boolean>("spotify_web_status"), value => value === true).catch(() => false) : Promise.resolve(false);
export async function spotifyWebDisconnect() {
  await invoke("spotify_web_disconnect");
  setMusicLink("spotifyWeb", false);
  clearProviderCatalogCache("spotify");
}
let nativeAuthorization: Promise<void> | undefined;
export function authorizeSpotifyPlayback(): Promise<void> {
  if (nativeAuthorization) return nativeAuthorization;
  nativeAuthorization = (async () => {
    clearProviderCatalogCache("spotify");
    await invoke("spotify_profile_link", { clientId: "", playback: true });
    for (;;) {
      const [receiver, grant] = await Promise.all([spotifyConnectStatus(), spotifyProfileStatus()]);
      if (!grant.pending) {
        if (!grant.error && receiver?.state === "connected" && await spotifyWebStatus()) return;
        throw new Error("Could not connect Spotify");
      }
      await new Promise(resolve => window.setTimeout(resolve, 500));
    }
  })().finally(() => { nativeAuthorization = undefined; });
  return nativeAuthorization;
}
export const spotifyConnectStatus = () => isTauri
  ? observeMusicLink("spotifyConnect", invoke<SpotifyConnectStatus>("spotify_connect_status"), value => value?.state === "connected").catch(() => null)
  : Promise.resolve(null);

let nativePreparation: Promise<SpotifyConnectStatus | null> | undefined;
/** Wait briefly for the native receiver that is restored in the background. */
function prepareSpotifyPlayback() {
  if (!isTauri) return Promise.resolve(null);
  if (nativePreparation) return nativePreparation;
  nativePreparation = (async () => {
    let status = await observeMusicLink("spotifyConnect", invoke<SpotifyConnectStatus>("spotify_connect_prepare"), value => value?.state === "connected").catch(() => null);
    const until = performance.now() + 8_000;
    while (status?.state === "connecting" && performance.now() < until) {
      await new Promise(resolve => window.setTimeout(resolve, 200));
      status = await spotifyConnectStatus();
    }
    return status;
  })().finally(() => { nativePreparation = undefined; });
  return nativePreparation;
}

export const pairSpotifyConnect = () => invoke<SpotifyConnectStatus>("spotify_connect_pair");
export const openSpotifyNetworkPermission = () => invoke<void>("spotify_connect_network_settings");
export const cancelSpotifyPairing = () => invoke<void>("spotify_connect_cancel").catch(() => {});
export const disconnectSpotifyConnect = () => {
  clearProviderCatalogCache("spotify");
  return invoke<SpotifyConnectStatus>("spotify_connect_disconnect").then(value => { setMusicLink("spotifyConnect", false); return value; });
};
export const spotifyConnectRecent = () => isTauri
  ? invoke<SpotifyRecentTrack[]>("spotify_connect_recent")
  : Promise.resolve([]);
export const replaySpotifyConnectTrack = (uri: string) => invoke<void>("spotify_connect_replay", { uri });
export const spotifyConnectPlayer = (change?: Partial<MusicOptions>) => isTauri
  ? invoke<MusicOptions | null>("spotify_connect_player", { change: change ?? null }).then(player => publishRemoteVolume("spotify", change?.volume, player))
  : Promise.resolve(null);
export type SpotifyQuality = "medium" | "high" | "veryHigh";
export const defaultSpotifyQuality: SpotifyQuality = "veryHigh";
export const spotifyConnectQuality = (quality?: SpotifyQuality) => isTauri
  ? invoke<SpotifyQuality>("spotify_connect_quality", { quality: quality ?? null })
  : Promise.resolve(quality ?? defaultSpotifyQuality);
export const spotifyConnectQueue = (change?: MusicQueueChange) => isTauri
  ? invoke<MusicQueueSnapshot | null>("spotify_connect_queue", { change: change ?? null })
  : Promise.resolve(null);

export type SpotifyCollectionKind = "artist" | "album" | "playlist";
export type SpotifyCollection = {
  description?: string;
  /** Listener count as Spotify words it on the artist page, e.g. "2.5M monthly listeners". */
  listeners?: string;
  /** Spotify id of the album's main artist, so the album page can open it. */
  artistId?: string;
  background?: string;
  id: string;
  kind: SpotifyCollectionKind;
  title: string;
  artist?: string;
  cover?: string;
};
export type SpotifyHome = { made: SpotifyCollection[]; mixes: SpotifyCollection[]; partial: boolean };
export const spotifyProfileHome = () => invoke<SpotifyHome>("spotify_profile_home", { timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC" });
export type SpotifyLibraryKind = "tracks" | "albums" | "artists" | "playlists";
export type SpotifyProfilePage = { items: SpotifyRecentTrack[] | SpotifyCollection[]; next: boolean; offset: number; after?: string };
export type SpotifyCatalog = { sections?: { id: string; title: string; shortcuts: boolean; items: SpotifyCollection[] }[]; detail?: SpotifyCollection; tracks: SpotifyRecentTrack[]; albums: SpotifyCollection[]; artists: SpotifyCollection[]; playlists: SpotifyCollection[] };
/** Set by the web catalog when the reading stopped before the end of a list (Spotify too
    slow, or the list kept changing): the answer is shown but neither cached nor kept. */
/** `continuesKnown`: the saved tracks were read down to those of `known`, unchanged after them. */
export type SpotifyWebCatalog = SpotifyCatalog & { incomplete?: boolean; continuesKnown?: boolean };
type WebReading = { latest?: SpotifyWebCatalog; watchers: Set<(catalog: SpotifyWebCatalog) => void> };
const webReadings = new Map<string, WebReading>();
// Another account, a sign-out or the cache turned off: rows read so far are never handed on.
onProviderCatalogCleared((provider) => { if (provider === "spotify") webReadings.forEach((reading) => { reading.latest = undefined; }); });
/** Whether a reading found what it was asked for (the saved tracks for that list, anything
    otherwise). An empty one is never kept: it is read again next time, since a page that had
    not drawn yet looks the same as an empty one. */
export function webCatalogHasRows(kind: string, id: string, catalog: Pick<SpotifyWebCatalog, "tracks" | "albums" | "artists" | "playlists" | "sections" | "detail">) {
  if (kind === "library" && id === "tracks") return !!catalog.tracks?.length;
  return !!(catalog.tracks?.length || catalog.albums?.length || catalog.artists?.length || catalog.playlists?.length || catalog.sections?.length);
}
/**
 * The catalog read from the signed-in web player. A library list arrives in steps: while the
 * hidden page scrolls through it, `onProgress` gets the rows read so far, in order. A screen
 * that asks for a list already being read (the Music tab and the Control Center) shares that
 * reading and its steps, starting from the rows read so far. `known`: the saved tracks kept from
 * a previous reading, newest first; the reading stops once it reaches them unchanged.
 */
export function spotifyWebCatalog(kind: string, id = "", onProgress?: (catalog: SpotifyWebCatalog) => void, known?: string[]): Promise<SpotifyWebCatalog> {
  const key = JSON.stringify(["web-v6", kind, id]);
  let reading = webReadings.get(key);
  if (!reading) webReadings.set(key, reading = { watchers: new Set() });
  const shared = reading;
  if (onProgress) {
    shared.watchers.add(onProgress);
    if (shared.latest) onProgress(shared.latest);
  }
  const request = catalogRequest("spotify", key, async () => {
    shared.latest = undefined;
    let stop: (() => void) | undefined;
    if (isTauri) {
      stop = await listen<{ kind: string; id: string; catalog: SpotifyWebCatalog }>("spotify-web-catalog-progress", ({ payload }) => {
        if (payload.kind !== kind || payload.id !== id) return;
        shared.latest = payload.catalog;
        shared.watchers.forEach((watch) => watch(payload.catalog));
      }).catch(() => undefined);
    }
    try { return await invoke<SpotifyWebCatalog>("spotify_web_catalog", { kind, id, known: known?.length ? known : null }); }
    finally {
      shared.latest = undefined;
      try { await stop?.(); } catch { /* The listener is already gone. */ }
    }
  }, (catalog) => !catalog.incomplete && !catalog.continuesKnown && webCatalogHasRows(kind, id, catalog));
  return request.finally(() => { if (onProgress) shared.watchers.delete(onProgress); });
}
export type SpotifyDetail = { collection: SpotifyCollection; tracks: SpotifyRecentTrack[]; albums: SpotifyCollection[]; nextTrackOffset?: number; nextAlbumOffset?: number };
type ApiArtist = { id?: string; name?: string };
type ApiImage = { url?: string | null; width?: number | null; height?: number | null };
type ApiItem = {
  description?: string;
  id?: string | null; uri?: string; type?: string; name?: string; images?: ApiImage[] | null;
  album?: ApiItem; artists?: ApiArtist[]; owner?: { display_name?: string }; duration_ms?: number;
  disc_number?: number; track_number?: number; tracks?: ApiPage; is_local?: boolean;
};
type ApiEntry = ApiItem & { track?: ApiItem; item?: ApiItem; album?: ApiItem; added_at?: string | null };
type ApiPage = { items?: (ApiEntry | null)[]; next?: string | null; offset?: number; limit?: number; cursors?: { after?: string | null } };
type ApiCatalog = { tracks?: ApiPage; albums?: ApiPage; artists?: ApiPage; playlists?: ApiPage };
type ApiDetail = { artist: ApiItem; albums?: ApiPage | null; popular?: ApiPage | null };

let wasProfileLinked = false;
export const spotifyProfileStatus = () => isTauri
  ? observeMusicLink("spotifyProfile", invoke<{ linked: boolean; configured: boolean; pending: boolean; error?: string | null }>("spotify_profile_status"), value => value?.linked === true).then(status => {
      if (wasProfileLinked && !status.linked) clearProviderCatalogCache("spotify");
      wasProfileLinked = status.linked;
      return status;
    })
  : Promise.resolve({ linked: false, configured: false, pending: false, error: null });

const browse = <T>(kind: string, options: { query?: string; id?: string; offset?: number; after?: string } = {}) =>
  catalogRequest("spotify", JSON.stringify([kind, options]), () => invoke<T>("spotify_profile_browse", { request: { kind, ...options } }));
const urlId = (value?: string | null) => value && /^[A-Za-z0-9]{22}$/.test(value) ? value : undefined;
const cover = (item?: ApiItem) => spotifyBestImage(item?.images);

function profileTrack(item: ApiItem | null | undefined, album = item?.album): SpotifyRecentTrack | undefined {
  const id = urlId(item?.id);
  if (!id || !item?.name || item.is_local || (item.type && item.type !== "track")) return;
  const artists = item.artists?.flatMap((artist) => artist.id && artist.name ? [{ id: artist.id, name: artist.name }] : []);
  return {
    uri: "spotify:track:" + id, title: item.name, artist: artists?.map(({ name }) => name).join(", ") ?? "", artists,
    album: album?.name, albumId: urlId(album?.id), cover: cover(album), discNumber: item.disc_number,
    trackNumber: item.track_number, duration: item.duration_ms == null ? undefined : item.duration_ms / 1000,
  };
}
function profileCollection(item: ApiItem | null | undefined, kind: SpotifyCollectionKind): SpotifyCollection | undefined {
  const id = urlId(item?.id);
  if (!id || !item?.name) return;
  return {
    id, kind, title: item.name, cover: cover(item), description: item.description,
    artist: kind === "playlist" ? item.owner?.display_name : item.artists?.map(({ name }) => name).filter(Boolean).join(", "),
    artistId: kind === "album" ? urlId(item.artists?.[0]?.id) : undefined,
  };
}
function list<T>(page: ApiPage | null | undefined, pick: (entry: ApiEntry) => T | undefined): T[] {
  return (page?.items ?? []).flatMap((entry) => {
    const item = entry && pick(entry);
    return item ? [item] : [];
  });
}
const trackRows = (page?: ApiPage | null, album?: ApiItem) => list(page, (entry) => {
  const track = profileTrack(entry.item ?? entry.track ?? entry, album);
  return track && entry.added_at ? { ...track, addedAt: entry.added_at } : track;
});
const collections = (page: ApiPage | null | undefined, kind: SpotifyCollectionKind, saved = false) =>
  list(page, (entry) => profileCollection(saved ? entry.album : entry, kind));
const nextOffset = (page?: ApiPage | null) => page?.next ? (page.offset ?? 0) + (page.limit ?? page.items?.length ?? 50) : undefined;

export async function spotifyRecentListening(): Promise<SpotifyRecentTrack[]> {
  const rows = trackRows(await browse<ApiPage>("recent"));
  return [...new Map(rows.map(track => [track.uri, track])).values()];
}

export async function spotifyProfilePage(kind: SpotifyLibraryKind, offset = 0, after?: string): Promise<SpotifyProfilePage> {
  const result = await browse<ApiPage & ApiCatalog>(kind, { offset, after });
  const page = kind === "artists" ? result.artists : result;
  const items = kind === "tracks" ? trackRows(page) : collections(page, ({ albums: "album", artists: "artist", playlists: "playlist" } as const)[kind], kind === "albums");
  return { items, next: !!page?.next, offset: nextOffset(page) ?? offset, after: page?.cursors?.after ?? undefined };
}
export async function spotifyProfileSearch(query: string, offset = 0) {
  const result = await browse<ApiCatalog>("search", { query, offset });
  return {
    tracks: trackRows(result.tracks), albums: collections(result.albums, "album"),
    artists: collections(result.artists, "artist"), playlists: collections(result.playlists, "playlist"),
    next: [result.tracks, result.albums, result.artists, result.playlists].some((page) => !!page?.next),
  };
}
export async function spotifyProfileDetails(collection: SpotifyCollection): Promise<SpotifyDetail> {
  const { kind, id } = collection;
  if (kind === "artist") {
    const result = await browse<ApiDetail>("artist", { id });
    return {
      collection: profileCollection(result.artist, kind) ?? collection,
      tracks: (result.popular as { tracks?: ApiEntry[] } | undefined)?.tracks?.flatMap((track) => {
        const item = profileTrack(track);
        return item ? [item] : [];
      }) ?? [], albums: collections(result.albums, "album"), nextAlbumOffset: nextOffset(result.albums),
    };
  }
  if (kind === "album") {
    const result = await browse<ApiItem>("album", { id });
    return {
      collection: profileCollection(result, kind) ?? collection, tracks: trackRows(result.tracks, result),
      albums: [], nextTrackOffset: nextOffset(result.tracks),
    };
  }
  const result = await browse<ApiPage>("playlist", { id });
  return { collection, tracks: trackRows(result), albums: [], nextTrackOffset: nextOffset(result) };
}
export async function spotifyProfileDetailPage(collection: SpotifyCollection, offset: number) {
  const { kind, id } = collection;
  const result = await browse<ApiPage>(kind === "artist" ? "artist-albums" : kind === "album" ? "album-tracks" : "playlist", { id, offset });
  return {
    albums: kind === "artist" ? collections(result, "album") : [],
    tracks: kind === "artist" ? [] : trackRows(result, kind === "album" ? { id, name: collection.title, images: collection.cover && [{ url: collection.cover }] || [] } : undefined),
    next: nextOffset(result),
  };
}
export async function playSpotifySelection(tracks: SpotifyRecentTrack[], selected: SpotifyRecentTrack, allowFirstAuthorization = false) {
  const index = tracks.indexOf(selected);
  const startIndex = index >= 0 ? index : tracks.findIndex(track => track.uri === selected.uri);
  if (startIndex < 0) throw new Error("spotify-selection");
  const receiver = await prepareSpotifyPlayback();
  if (receiver?.state !== "connected") {
    // Clicking play can request the initial consent when the catalog is already linked.
    // A cached receiver that is starting, offline or expired must never open OAuth here.
    if (!allowFirstAuthorization || receiver?.state !== "idle" || receiver.saved || receiver.error) {
      throw new Error("spotify-receiver-unavailable");
    }
    await authorizeSpotifyPlayback();
  }
  const chosen = tracks[startIndex];
  announceSpotifyTrack({ ...chosen, cover: spotifyLargeImage(chosen.cover) });
  return invoke<void>("spotify_connect_play_catalog", { uris: tracks.map(track => track.uri), startIndex })
    .catch((error) => { withdrawSpotifyTrack(); throw error; });
}

/** Per card ("kind:id"): the sharpest square picture and the wide banner Spotify keeps for it.
    A card Spotify could not be asked about (no session yet, a timeout) is left out; `null`
    when the whole request failed. Neither means the card has no pictures. */
export type SpotifyCardArt = Record<string, [string | null, string | null]>;
export const spotifyCardArt = (cards: [string, string][]): Promise<SpotifyCardArt | null> => isTauri
  ? invoke<SpotifyCardArt>("spotify_card_art", { cards }).catch(() => null)
  : Promise.resolve(Object.fromEntries(cards.map(([kind, id]) => [kind + ":" + id, [null, null]])) as SpotifyCardArt);

/** The sharpest picture of a Spotify image list. The Web API lists the sizes of one picture
    in no guaranteed order; a size it leaves out counts as unknown and loses to any known one. */
export function spotifyBestImage(images?: ApiImage[] | null): string | undefined {
  let best: string | undefined;
  let area = -1;
  for (const image of images ?? []) {
    if (!image?.url) continue;
    const size = (image.width ?? 0) * (image.height ?? image.width ?? 0);
    if (size > area) { best = image.url; area = size; }
  }
  return best;
}

/** Spotify serves each image in several sizes; prefer the largest square one (640 px),
    which covers a tile even on a 4K screen. */
export function spotifyLargeImage<T extends string | null | undefined>(url: T): T {
  if (!url) return url;
  return url.replace(/(\/image\/ab67616d)(?:00001e02|00004851|0000f178)/, "$10000b273")
    .replace(/(\/image\/ab676161)(?:0000f178|00005174)/, "$10000e5eb")
    .replace(/(\/image\/ab67706c0000)bebb/, "$1da84")
    .replace(/^(https:\/\/mosaic\.scdn\.co\/)(?:60|300)\//, "$1640/") as T;
}

/** Candidates for a picture drawn across the screen, sharpest first. An album cover also
    exists as its original upload (about 2000 px); the next candidates are the fallbacks
    when that size is missing. */
export function spotifyFullImage(url?: string | null): string[] {
  if (!url) return [];
  const large = spotifyLargeImage(url);
  const original = large.replace(/(\/image\/ab67616d0000)b273/, "$182c1");
  return [...new Set([original, large, url])];
}
