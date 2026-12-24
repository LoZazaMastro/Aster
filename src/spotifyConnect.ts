import { observeMusicLink, setMusicLink } from "./serviceLinks";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { catalogRequest, clearProviderCatalogCache, onProviderCatalogCleared } from "./providerCatalogCache";
import { api, isTauri } from "./api";
import { t } from "./i18n";
import { publishRemoteVolume } from "./musicPlayer";
import { announceSpotifyTrack, clearSpotifySession, confirmSpotifyTrack, withdrawSpotifyTrack } from "./spotifyNowPlaying";
import type { MusicOptions, MusicQueueChange, MusicQueueSnapshot } from "./musicPlayer";

export type SpotifyConnectStatus = {
  state: "idle" | "discovering" | "connecting" | "connected" | "error";
  registering?: boolean;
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
    // Rust allows 180 s for consent, 12 s for exchange and 53 s for Connect.
    // A lost local reply must not keep this shared first authorization alive.
    const deadline = performance.now() + 270_000;
    await playbackReply(invoke("spotify_profile_link", { clientId: "", playback: true }), 28_000);
    while (performance.now() < deadline) {
      const grant = await playbackReply(spotifyProfileStatus(), Math.min(28_000, deadline - performance.now()));
      if (!grant.pending) {
        // The native task registers the receiver before marking the grant complete.
        // Reading these concurrently could pair a new grant with a stale receiver.
        if (!grant.error && (await receiverStatus("spotify_connect_status", 28_000))?.state === "connected"
          && await playbackReply(spotifyWebStatus(), 28_000)) return;
        throw new Error(receiverReason(grant.error) ?? "Could not connect Spotify");
      }
      await new Promise(resolve => window.setTimeout(resolve, 500));
    }
    throw new Error("Could not connect Spotify");
  })().finally(() => { nativeAuthorization = undefined; });
  return nativeAuthorization;
}
export const spotifyConnectStatus = () => isTauri
  ? receiverStatus("spotify_connect_status")
  : Promise.resolve(null);

let nativePreparation: Promise<SpotifyConnectStatus | null> | undefined;

// An IPC reply can be lost even after the player has finished. Stop waiting,
// without sending another transport command or changing what is playing.
function playbackReply<T>(request: Promise<T>, milliseconds: number, expired?: () => void): Promise<T> {
  let timer: number | undefined;
  const deadline = new Promise<never>((_, reject) => {
    timer = window.setTimeout(() => {
      reject("playback-timeout");
      expired?.();
    }, milliseconds);
  });
  return Promise.race([request, deadline]).finally(() => window.clearTimeout(timer));
}

function receiverStatus(command: "spotify_connect_prepare" | "spotify_connect_status", budget?: number) {
  const request = invoke<SpotifyConnectStatus>(command);
  const reply = budget === undefined ? request : playbackReply(request, budget);
  return observeMusicLink("spotifyConnect", reply, value => value?.state === "connected").catch(() => null);
}

/** Wait briefly for the native receiver that is restored in the background. */
function prepareSpotifyPlayback() {
  if (!isTauri) return Promise.resolve(null);
  if (nativePreparation) return nativePreparation;
  nativePreparation = (async () => {
    // Rust starts the first 25 s timer after preparing the audio output.
    // Allow setup time, then extend once when registration actually starts.
    const phaseBudget = 28_000;
    let status = await receiverStatus("spotify_connect_prepare", phaseBudget);
    const started = performance.now();
    let until = started + phaseBudget;
    let registering = !!status?.registering;
    while (status?.state === "connecting" && performance.now() < until) {
      await new Promise(resolve => window.setTimeout(resolve, 200));
      status = await receiverStatus("spotify_connect_status", Math.max(200, until - performance.now()));
      if (status?.registering && !registering) {
        registering = true;
        until = Math.min(started + 2 * phaseBudget, performance.now() + phaseBudget);
      }
    }
    return status;
  })().finally(() => { nativePreparation = undefined; });
  return nativePreparation;
}

export const pairSpotifyConnect = () => invoke<SpotifyConnectStatus>("spotify_connect_pair");
export const openSpotifyNetworkPermission = () => invoke<void>("spotify_connect_network_settings");
export const cancelSpotifyPairing = () => invoke<void>("spotify_connect_cancel").catch(() => {});
export const disconnectSpotifyConnect = () => {
  const choice = ++playbackChoice;
  withdrawSpotifyTrack();
  clearProviderCatalogCache("spotify");
  return invoke<SpotifyConnectStatus>("spotify_connect_disconnect").then(value => {
    if (choice === playbackChoice) {
      clearSpotifySession();
      setMusicLink("spotifyConnect", false);
    }
    return value;
  });
};
export const spotifyConnectRecent = () => isTauri
  ? invoke<SpotifyRecentTrack[]>("spotify_connect_recent")
  : Promise.resolve([]);
export const replaySpotifyConnectTrack = (uri: string) => invoke<void>("spotify_connect_replay", { uri });
// Leave headroom for the native 3 s control and 11 s queue deadlines.
export { playbackReply };
export const spotifyConnectPlayer = (change?: Partial<MusicOptions>) => isTauri
  ? playbackReply(invoke<MusicOptions | null>("spotify_connect_player", { change: change ?? null }), 6_000,
      change ? () => api.log("warn", "Spotify Connect: control reply timeout") : undefined)
      .then(player => publishRemoteVolume("spotify", change?.volume, player))
  : Promise.resolve(null);
export type SpotifyQuality = "medium" | "high" | "veryHigh";
export const defaultSpotifyQuality: SpotifyQuality = "veryHigh";
export const spotifyConnectQuality = (quality?: SpotifyQuality) => isTauri
  ? invoke<SpotifyQuality>("spotify_connect_quality", { quality: quality ?? null })
  : Promise.resolve(quality ?? defaultSpotifyQuality);
export const spotifyConnectQueue = (change?: MusicQueueChange) => isTauri
  ? playbackReply(invoke<MusicQueueSnapshot | null>("spotify_connect_queue", { change: change ?? null }), 15_000,
      change ? () => api.log("warn", "Spotify Connect: queue reply timeout") : undefined)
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
  /** From the playlist itself, not the album layers on an activity card. */
  coverById?: boolean;
  /** How many entries Spotify gives the list, as its own app counts them. */
  trackCount?: number;
  /** Where the service reads the collection, when its id alone does not say. */
  path?: string;
  /** A Home card that is a single track: chosen, it plays. */
  track?: SpotifyRecentTrack;
};
export type SpotifyHome = { made: SpotifyCollection[]; mixes: SpotifyCollection[]; partial: boolean };
export const spotifyProfileHome = async () => {
  const home = await invoke<SpotifyHome>("spotify_profile_home", { timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC" });
  for (const card of [...home.made, ...home.mixes]) if (card.kind === "playlist" && card.cover) card.coverById = true;
  return home;
};
export type SpotifyLibraryKind = "tracks" | "albums" | "artists" | "playlists";
export type SpotifyProfilePage = { items: SpotifyRecentTrack[] | SpotifyCollection[]; next: boolean; offset: number; after?: string; incomplete?: boolean };
export type SpotifyCatalog = { sections?: { id: string; title: string; shortcuts: boolean; items: SpotifyCollection[] }[]; detail?: SpotifyCollection; tracks: SpotifyRecentTrack[]; albums: SpotifyCollection[]; artists: SpotifyCollection[]; playlists: SpotifyCollection[] };
/** Set by the web catalog when the reading stopped before the end of a list (Spotify too
    slow, or the list kept changing): the answer is shown but neither cached nor kept. */
/** `continuesKnown`: the saved tracks were read down to those of `known`, unchanged after them. */
export type SpotifyWebCatalog = SpotifyCatalog & { incomplete?: boolean; continuesKnown?: boolean };
type WebReading = {
  request?: Promise<SpotifyWebCatalog>;
  latest?: SpotifyWebCatalog;
  watchers: Set<(catalog: SpotifyWebCatalog) => void>;
};
const webReadings = new Map<string, WebReading>();
// Another account, a sign-out or the cache turned off: rows read so far are never handed on.
onProviderCatalogCleared((provider) => { if (provider === "spotify") webReadings.clear(); });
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
  const key = JSON.stringify([kind === "home" ? "web-v7" : "web-v6", kind, id]);
  let reading = webReadings.get(key);
  if (!reading) webReadings.set(key, reading = { watchers: new Set() });
  const shared = reading;
  const checkSession = () => {
    if (webReadings.get(key) !== shared) throw new Error("Spotify session changed");
  };
  if (onProgress) {
    shared.watchers.add(onProgress);
    if (shared.latest) onProgress(shared.latest);
  }
  // Even with storage disabled, two screens can watch one live reading.
  shared.request ??= catalogRequest("spotify", key, async () => {
    shared.latest = undefined;
    // The old hidden page may still emit rows while its successor waits for the Rust gate.
    const readingId = crypto.randomUUID();
    let stop: (() => void) | undefined;
    if (isTauri) {
      stop = await listen<{ readingId: string; kind: string; id: string; catalog: SpotifyWebCatalog }>("spotify-web-catalog-progress", ({ payload }) => {
        if (payload.readingId !== readingId || webReadings.get(key) !== shared || payload.kind !== kind || payload.id !== id) return;
        shared.latest = payload.catalog;
        shared.watchers.forEach((watch) => watch(payload.catalog));
      }).catch(() => undefined);
    }
    try {
      checkSession();
      const catalog = await invoke<SpotifyWebCatalog>("spotify_web_catalog", { kind, id, readingId, known: known?.length ? known : null });
      // The DOM reader rejects album images on a playlist. An album-shaped URL
      // returned after that pass comes from the playlist's own page or oEmbed.
      const mark = (card: SpotifyCollection) => {
        if (card.kind === "playlist" && card.cover && /\/image\/ab6761/i.test(card.cover)) card.coverById = true;
      };
      catalog.playlists?.forEach(mark);
      catalog.sections?.forEach(section => section.items.forEach(mark));
      if (catalog.detail) mark(catalog.detail);
      return catalog;
    } finally {
      shared.latest = undefined;
      try { await stop?.(); } catch { /* The listener is already gone. */ }
    }
  }, (catalog) => !catalog.incomplete && !catalog.continuesKnown && webCatalogHasRows(kind, id, catalog)).then(value => {
    checkSession();
    return value;
  }).finally(() => {
    shared.watchers.clear();
    // A previous account can finish after the new account opens the same list.
    if (webReadings.get(key) === shared) webReadings.delete(key);
  });
  return shared.request;
}
export type SpotifyDetail = { collection: SpotifyCollection; tracks: SpotifyRecentTrack[]; albums: SpotifyCollection[]; nextTrackOffset?: number; nextAlbumOffset?: number; incomplete?: boolean };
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

const browse = <T>(kind: string, options: { query?: string; id?: string; offset?: number; after?: string } = {}, keep?: (value: T) => boolean) =>
  catalogRequest("spotify", JSON.stringify([kind, options]), () => invoke<T>("spotify_profile_browse", { request: { kind, ...options } }), keep);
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
  // Spotify's DJ is a hosted radio, not a playlist: spotify_home.rs leaves it out the same way.
  if (!id || !item?.name || (kind === "playlist" && id === "37i9dQZF1EYkqdzj48dyYq")) return;
  return {
    id, kind, title: item.name, cover: cover(item), description: item.description,
    ...(kind === "playlist" && item.images?.length ? { coverById: true } : {}),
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
// Spotify may filter a whole page. Advance by its server position, never by
// the number of playable rows. A repeated position is not the end of the list.
function offsetPage(page: ApiPage | null | undefined, expected = 0) {
  if (!page || !Array.isArray(page.items) || (page.offset != null && page.offset !== expected)) {
    return { page: undefined, next: undefined, incomplete: true };
  }
  if (!page.next) return { page, next: undefined, incomplete: false };
  const position = /[?&]offset=([^&#]*)/.exec(page.next)?.[1];
  const next = position == null ? expected + (page.limit ?? page.items.length) : /^\d+$/.test(position) ? Number(position) : NaN;
  if (!Number.isSafeInteger(next) || next <= expected) return { page, next: undefined, incomplete: true };
  return { page, next, incomplete: false };
}

export async function spotifyRecentListening(): Promise<SpotifyRecentTrack[]> {
  const rows = trackRows(await browse<ApiPage>("recent"));
  return [...new Map(rows.map(track => [track.uri, track])).values()];
}

export async function spotifyProfilePage(kind: SpotifyLibraryKind, offset = 0, after?: string): Promise<SpotifyProfilePage> {
  if (kind === "artists") {
    const result = await browse<ApiCatalog>(kind, { offset, after });
    const page = result.artists;
    const cursor = urlId(page?.cursors?.after);
    const incomplete = !page || !Array.isArray(page.items) || (!!page.next && (!cursor || cursor === after));
    return { items: collections(page, "artist"), next: !!page?.next && !incomplete, offset, after: cursor, incomplete };
  }
  const { page, next, incomplete } = await browseOffsetPage(kind, { offset, after });
  const items = kind === "tracks" ? trackRows(page) : collections(page, kind === "albums" ? "album" : "playlist", kind === "albums");
  return { items, next: next != null, offset: next ?? offset, incomplete };
}
// A bad offset should be retried on the next visit, not replayed for the API cache lifetime.
async function browseOffsetPage(kind: string, options: { id?: string; offset?: number; after?: string }) {
  const result = await browse<ApiPage>(kind, options, value => !offsetPage(value, options.offset).incomplete);
  return offsetPage(result, options.offset);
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
    const result = await browse<ApiDetail>("artist", { id }, value => !offsetPage(value.albums).incomplete);
    const { page, next, incomplete } = offsetPage(result.albums);
    return {
      collection: profileCollection(result.artist, kind) ?? collection,
      tracks: (result.popular as { tracks?: ApiEntry[] } | undefined)?.tracks?.flatMap((track) => {
        const item = profileTrack(track);
        return item ? [item] : [];
      }) ?? [], albums: collections(page, "album"), nextAlbumOffset: next, incomplete,
    };
  }
  if (kind === "album") {
    const result = await browse<ApiItem>("album", { id }, value => !offsetPage(value.tracks).incomplete);
    const { page, next, incomplete } = offsetPage(result.tracks);
    return {
      collection: profileCollection(result, kind) ?? collection, tracks: trackRows(page, result),
      albums: [], nextTrackOffset: next, incomplete,
    };
  }
  const { page, next, incomplete } = await browseOffsetPage("playlist", { id });
  return { collection, tracks: trackRows(page), albums: [], nextTrackOffset: next, incomplete };
}
export async function spotifyProfileDetailPage(collection: SpotifyCollection, offset: number) {
  const { kind, id } = collection;
  const endpoint = kind === "artist" ? "artist-albums" : kind === "album" ? "album-tracks" : "playlist";
  const { page, next, incomplete } = await browseOffsetPage(endpoint, { id, offset });
  return {
    albums: kind === "artist" ? collections(page, "album") : [],
    tracks: kind === "artist" ? [] : trackRows(page, kind === "album" ? { id, name: collection.title, images: collection.cover && [{ url: collection.cover }] || [] } : undefined),
    next, incomplete,
  };
}
// Match the receiver's queue bound without dropping a choice deep in a large
// library. Keep repeated entries in order and ignore non-track rows from caches.
function spotifySelection(tracks: SpotifyRecentTrack[], selected: SpotifyRecentTrack) {
  const match = tracks.indexOf(selected);
  const index = match >= 0 ? match : tracks.findIndex(track => track.uri === selected.uri);
  const valid = (track: SpotifyRecentTrack) => /^spotify:track:[A-Za-z0-9]{22}$/.test(track.uri);
  if (index < 0 || !valid(selected)) throw new Error("spotify-selection");
  const uris: string[] = [];
  let startIndex = 0;
  for (const [position, track] of tracks.entries()) {
    if (!valid(track)) continue;
    if (position === index) startIndex = uris.length;
    uris.push(track.uri);
  }
  const limit = 10_000;
  const from = Math.max(0, Math.min(startIndex, uris.length - limit));
  return { uris: uris.slice(from, from + limit), startIndex: startIndex - from };
}

/** What the player reads when a Spotify song doesn't start: the reason, not a generic failure (issue #12). */
export function spotifyPlaybackMessage(error: unknown) {
  const code = typeof error === "string" ? error : error instanceof Error ? error.message : "";
  // The reason reaches the log too: a report then says why the song did not start, not only that it didn't.
  void api.log("warn", `spotify: playback did not start (${/^[a-z0-9-]{1,48}$/.test(code) ? code : "no known reason"})`);
  switch (code) {
    case "premium-required": return t("Spotify Connect in Aster requires Spotify Premium");
    case "spotify-port-busy": return t("Another program is using the connection Spotify needs. Close it and try again");
    case "audio-key-refused": return t("Spotify won't unlock this song for your account right now. Try another one, or play it in the Spotify app");
    case "track-unavailable": return t("This song isn't available on Spotify");
    case "playback-timeout": return t("Spotify took too long to start the song");
    default: return t("Could not control playback");
  }
}

const receiverErrors = new Set([
  "authentication", "premium-required", "network-permission", "credential-storage",
  "discovery", "pairing-timeout", "connection-timeout", "disconnected", "audio-output",
]);

function receiverReason(error: unknown) {
  if (typeof error !== "string" || !receiverErrors.has(error)) return undefined;
  // The receiver already reports failures. Keep the selection context without counting a second failure.
  if (isTauri) api.log("info", `Spotify Connect: selection blocked by ${error}`);
  return error;
}

let playbackChoice = 0;
/** `shuffle`: «Shuffle play» (true) and «Play all» (false) set the order; left out, the one in force stays. */
export async function playSpotifySelection(tracks: SpotifyRecentTrack[], selected: SpotifyRecentTrack, allowFirstAuthorization = false, shuffle?: boolean) {
  const queue = { ...spotifySelection(tracks, selected), ...(shuffle === undefined ? {} : { shuffle }) };
  const choice = ++playbackChoice;
  try {
    const receiver = await prepareSpotifyPlayback();
    if (choice !== playbackChoice) return;
    if (receiver?.state !== "connected") {
      // Only a first consent may open the account screen. Never do this on reconnect.
      if (!allowFirstAuthorization || receiver?.state !== "idle" || receiver.saved || receiver.error) {
        if (isTauri && !receiver) api.log("warn", "Spotify Connect: receiver status unavailable");
        throw new Error(receiverReason(receiver?.error) ?? "spotify-receiver-unavailable");
      }
      await authorizeSpotifyPlayback();
      if (choice !== playbackChoice) return;
    }
    announceSpotifyTrack({ ...selected, cover: spotifyLargeImage(selected.cover) });
    // Rust waits up to 20 s for Playing. Allow time for dispatch and delivery.
    const start = () => playbackReply(invoke<void>("spotify_connect_play_catalog", queue), 28_000, () => {
      if (isTauri && choice === playbackChoice) api.log("warn", "Spotify Connect: Play reply timeout after 28000 ms");
    });
    try {
      await start();
    } catch (error) {
      // The access point may close between preparation and dispatch. Reconnect
      // once, only for this selection and never for unavailable or paused tracks.
      if (choice !== playbackChoice || error !== "disconnected") throw error;
      const resumed = await prepareSpotifyPlayback();
      if (choice !== playbackChoice) return;
      if (resumed?.state !== "connected") {
        const reason = receiverReason(resumed?.error);
        if (reason && reason !== error) throw new Error(reason);
        throw error;
      }
      await start();
    }
    if (choice === playbackChoice) confirmSpotifyTrack();
  } catch (error) {
    if (choice !== playbackChoice) return;
    withdrawSpotifyTrack();
    if (error !== "superseded") throw error;
  }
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
