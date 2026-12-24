import { musicLibrary, type Track } from "../asterApi";
import { locale, t } from "../i18n";
import { restoreLastPlayedTrack, startTrack, useMusic } from "../music";
import { useServiceLinks } from "../serviceLinks";
import { loadSpotifyPage, rememberedSpotifyPage, spotifyPageKey, withRememberedRest, type SpotifyPage, type SpotifyRequest } from "../spotifyCatalog";
import {
  playSpotifySelection, spotifyWebStatus, spotifyProfileHome, spotifyConnectStatus, spotifyProfileDetailPage,
  spotifyProfileDetails, spotifyProfilePage, spotifyProfileSearch, spotifyProfileStatus, spotifyWebCatalog,
  type SpotifyCollection, type SpotifyLibraryKind, type SpotifyRecentTrack,
} from "../spotifyConnect";
import { loadYouTubePage, playYouTubeSelection, rememberedYouTubePage } from "../youtubeMusicCatalog";

export type MusicSource = "local" | "spotify" | "youtubeMusic";
export type BrowseTab = "home" | "search" | "library";
export type Kind = "track" | "album" | "artist" | "playlist";
export type MusicItem = {
  id: string; title: string; kind: Kind; subtitle?: string | null; art?: string | null;
  local?: Track; spotify?: SpotifyRecentTrack; collection?: SpotifyCollection;
  children?: MusicItem[]; shelf?: string;
  /** The row comes from YouTube Music: drawn from the same fields as a Spotify row, played by its own player. */
  youtube?: boolean;
};
export type MusicPage = { items: MusicItem[]; sections?: {id:string; title:string; items:MusicItem[]}[]; message?: string; more?: () => Promise<MusicPage>;
  /** More of the list is still arriving. */ loading?: boolean;
  /** Keep the available rows, but read again on the next visit. */ incomplete?: boolean };
export const kinds = { tracks: "track", albums: "album", artists: "artist", playlists: "playlist" } as const;
export const kindLabels = { track: "Tracks", album: "Albums", artist: "Artists", playlist: "Playlists" } as const;
export const searchKinds = ["artist", "track", "album"] as const;

function shelvesPage(shelves: {id:string; title:string; items:MusicItem[]}[]): MusicPage {
  const sections = shelves.filter(s => s.items.length).map(s => ({
    ...s, items:s.items.map(item => ({...item, id:s.id + ":" + item.id, shelf:s.id})),
  }));
  return {sections, items:sections.flatMap(s => s.items)};
}

function searchResults(items: MusicItem[]): MusicPage {
  return { items: searchKinds.flatMap(kind => {
    const results = items.filter(item => item.kind === kind);
    return kind === "track" ? results.slice(0, 10) : results;
  }) };
}

function trackItem(track: SpotifyRecentTrack): MusicItem {
  return { id: track.uri, title: track.title, subtitle: track.artist, art: track.cover, kind: "track", spotify: track };
}
function collectionItem(collection: SpotifyCollection): MusicItem {
  return { id: collection.kind + ":" + collection.id, title: collection.title, subtitle: collection.artist,
    art: collection.cover, kind: collection.kind, collection };
}
function localItem(track: Track): MusicItem {
  return { id: track.path, title: track.title || track.path.split(/[\\/]/).pop() || track.path,
    subtitle: track.artist, art: track.cover, kind: "track", local: track };
}

// A scan belongs to a single visit to the widget. Its groups are built on the
// first album or artist request and discarded with the scan.
type LocalLibrary = { items: MusicItem[]; groups?: { language: string; rows: MusicItem[] } };
export async function loadMusicFolders(paths: string[]): Promise<LocalLibrary> {
  const results = await Promise.allSettled(paths.map(path => musicLibrary(path)));
  if (results.length && results.every(result => result.status === "rejected")) throw new Error("music-library");
  const unique = new Map<string, Track>();
  for (const result of results) if (result.status === "fulfilled") {
    for (const track of result.value) unique.set(track.path.toLowerCase(), track);
  }
  const tracks = [...unique.values()];
  restoreLastPlayedTrack(tracks);
  return { items: tracks.map(localItem) };
}

function groupTracks(items: MusicItem[]) {
  const albums = new Map<string, MusicItem>();
  const artists = new Map<string, MusicItem>();
  const add = (map: Map<string, MusicItem>, key: string, item: MusicItem, track: MusicItem) => {
    const prior = map.get(key);
    if (prior?.children) prior.children.push(track);
    else map.set(key, { ...item, id: key, children: [track] });
  };
  for (const item of items) {
    const track = item.local ?? item.spotify;
    if (!track) continue;
    if (track.album) {
      const id = item.local ? item.local.path.replace(/[\\/][^\\/]+$/, "") : item.spotify?.albumId || track.artist;
      add(albums, "album:" + id + ":" + track.album, { ...item, kind: "album", title: track.album }, item);
    }
    const names = item.spotify?.artists?.map(a => a.name) ?? track.artist.split(";").map(s => s.trim()).filter(Boolean);
    for (const name of names) {
      const art = item.local?.artistPortraits?.[name] ?? item.local?.artistPortrait ?? item.spotify?.artists?.find(a => a.name === name)?.image;
      add(artists, "artist:" + name, { id: name, title: name, kind: "artist", art }, item);
    }
  }
  for (const album of albums.values()) album.children?.sort((a, b) => {
    const ta = a.local ?? a.spotify, tb = b.local ?? b.spotify;
    return (ta?.discNumber ?? 1) - (tb?.discNumber ?? 1) || (ta?.trackNumber ?? Infinity) - (tb?.trackNumber ?? Infinity);
  });
  return [...albums.values(), ...artists.values()].sort((a,b) => a.title.localeCompare(b.title, locale()));
}
function fromTracks(library: LocalLibrary, tab: BrowseTab, query: string, filter: SpotifyLibraryKind): MusicPage {
  const { items } = library;
  if (tab === "library" && filter === "tracks") return { items };
  const language = locale();
  if (library.groups?.language !== language) library.groups = { language, rows: groupTracks(items) };
  const groups = library.groups.rows;
  if (tab === "library") return { items: groups.filter(row => row.kind === kinds[filter]) };
  if (tab === "search") {
    const needle = query.trim().toLocaleLowerCase(language);
    return searchResults([...items, ...groups].filter(row =>
      [row.title, row.subtitle, row.local?.album, row.spotify?.album].some(v => v?.toLocaleLowerCase(language).includes(needle))));
  }
  return { items: [...items.slice(0, 12), ...groups.filter(r => r.kind === "album").slice(0, 8), ...groups.filter(r => r.kind === "artist").slice(0, 8)] };
}
async function spotifySaved(kind: SpotifyLibraryKind, offset = 0, after?: string): Promise<MusicPage> {
  const page = await spotifyProfilePage(kind, offset, after);
  return { items: page.items.map(row => "uri" in row ? trackItem(row) : collectionItem(row)),
    more: page.next ? () => spotifySaved(kind, page.offset, page.after) : undefined };
}
async function spotifySearch(query: string): Promise<MusicPage> {
  const found = await spotifyProfileSearch(query);
  return searchResults([...found.artists.map(collectionItem), ...found.tracks.map(trackItem), ...found.albums.map(collectionItem)]);
}
async function spotifyDetails(collection: SpotifyCollection, offset?: number): Promise<MusicPage> {
  const detail = offset == null ? await spotifyProfileDetails(collection) : await spotifyProfileDetailPage(collection, offset);
  const next = "next" in detail ? detail.next : detail.nextTrackOffset ?? detail.nextAlbumOffset;
  return { items: [...detail.tracks.map(trackItem), ...detail.albums.map(collectionItem)],
    more: next != null ? () => spotifyDetails(collection, next) : undefined };
}

export async function musicCatalog(source: MusicSource, tab: BrowseTab, query: string,
  filter: SpotifyLibraryKind, collection: MusicItem | undefined, local: () => Promise<LocalLibrary>): Promise<MusicPage> {
  if (collection?.children) return { items: collection.children };
  if (tab === "search" && !query && !collection) return { items: [] };
  if (source === "local") return fromTracks(await local(), tab, query, filter);
  const profile = await spotifyProfileStatus().catch(() => null);
  const home = tab === "home" && !collection;
  const web = home && await spotifyWebStatus().catch(() => false);
  if (profile?.linked && !web) {
    if (collection?.collection) return spotifyDetails(collection.collection);
    if (tab === "library") return spotifySaved(filter);
    if (tab === "search") return spotifySearch(query);
    const personal = await spotifyProfileHome();
    return shelvesPage([
      {id:"made",title:t("Made for you"),items:personal.made.map(collectionItem)},
      {id:"mixes",title:t("Your top mixes"),items:personal.mixes.map(collectionItem)},
    ]);
  }
  const connection = await spotifyConnectStatus();
  if (!web && !connection?.saved && connection?.state !== "connected") return { items: [], message: "Not connected" };
  const catalog = await spotifyWebCatalog(collection?.collection?.kind ?? tab,
    collection?.collection?.id ?? (tab === "search" ? query : tab === "library" ? filter === "tracks" ? "tracks" : "all" : ""));
  if (home) return shelvesPage((catalog.sections ?? []).map(section=>({
    id:section.id, title:section.title, items:section.items.map(collectionItem),
  })));
  const items = [...catalog.tracks.map(trackItem), ...catalog.albums.map(collectionItem),
    ...catalog.artists.map(collectionItem), ...catalog.playlists.map(collectionItem)];
  if (tab === "search" && !collection) return searchResults(items);
  return { items: tab === "library" && !collection ? items.filter(row => row.kind === kinds[filter]) : items };
}

export async function playMusicItem(item: MusicItem, siblings: MusicItem[]) {
  const tracks = siblings.filter(row => row.kind === "track" && (!item.shelf || row.shelf===item.shelf));
  if (item.local) {
    const queue = tracks.flatMap(row => row.local ? [row.local] : []);
    startTrack(queue, queue.findIndex(track => track.path === item.local!.path));
  } else if (item.spotify && item.youtube) {
    await playYouTubeSelection(tracks.flatMap(row => row.spotify ? [row.spotify] : []), item.spotify);
  } else if (item.spotify) {
    await playSpotifySelection(tracks.flatMap(row => row.spotify ? [row.spotify] : []), item.spotify);
  }
}

/** Plays these tracks from the first (or, shuffled, from any), the rest queued after it. */
export async function playMusicTracks(items: MusicItem[], shuffle: boolean) {
  const tracks = items.filter(row => row.kind === "track" && (row.local || row.spotify));
  if (!tracks.length) throw new Error("empty-collection");
  if (tracks[0].local) {
    const queue = tracks.flatMap(row => row.local ? [row.local] : []);
    useMusic.setState({ shuffle });
    startTrack(queue, shuffle ? Math.floor(Math.random() * queue.length) : 0, true, true);
    return;
  }
  const order = tracks.flatMap(row => row.spotify ? [row.spotify] : []);
  if (tracks[0].youtube) return playYouTubeSelection(order, order[shuffle ? Math.floor(Math.random() * order.length) : 0], false, shuffle);
  // The list goes in its own order and the player shuffles it: its shuffle button then shows the truth,
  // and turning it off gives the album back in order.
  await playSpotifySelection(order, order[shuffle ? Math.floor(Math.random() * order.length) : 0], false, shuffle);
}

// ---- An album, a playlist or an artist, opened ----

/** What an opened collection holds: an album's or a playlist's tracks; an artist's albums
    and tracks (Spotify: the popular tracks first, as its page lists them). */
export function collectionRows(source: MusicSource, item: MusicItem): MusicItem[] | undefined {
  if (source === "local" || item.children) {
    const tracks = item.children ?? [];
    if (item.kind !== "artist") return tracks;
    return [...groupTracks(tracks).filter(row => row.kind === "album"), ...tracks];
  }
  return undefined;
}

/** An opened collection is read to its end (every page), so A on any of its tracks queues
    the whole list: the bound only stops a list that would never end. */
const WHOLE = 1000;
function spotifyRequest(filter: SpotifyLibraryKind, item?: MusicItem): SpotifyRequest | undefined {
  const remote = item?.collection;
  if (item && (!remote || item.kind === "track")) return undefined;
  const { spotifyWeb, spotifyProfile } = useServiceLinks.getState();
  return { tab: "library", group: item && remote ? { kind: item.kind as "album" | "artist" | "playlist", remote } : undefined, query: "", filter,
    extraPage: item ? WHOLE : 0, webCatalog: !spotifyProfile, webLinked: spotifyWeb };
}

function groupPage(item: MusicItem, page: SpotifyPage): MusicPage {
  // An album page lists its tracks without pictures: each shows the album's cover.
  const albumCover = item.kind === "album" ? page.value.detail?.cover ?? item.art : undefined;
  const tracks = page.value.tracks.map((track) => trackItem(albumCover && !track.cover ? { ...track, cover: albumCover } : track));
  const albums = page.value.albums.map(collectionItem);
  return { items: item.kind === "artist" ? [...tracks, ...albums] : tracks, incomplete: page.incomplete || page.partial };
}

/** The collection as it was last read (this session or the previous one), shown at once. */
export function rememberedMusicCollection(source: MusicSource, item: MusicItem): MusicPage | undefined {
  const rows = collectionRows(source, item);
  if (rows) return { items: rows };
  if (source === "youtubeMusic") {
    const asked = youtubeRequest("tracks", item);
    const kept = asked && rememberedYouTubePage(spotifyPageKey(asked));
    return kept ? fromYouTube(groupPage(item, kept)) : undefined;
  }
  const request = spotifyRequest("tracks", item);
  const page = request && rememberedSpotifyPage(spotifyPageKey(request));
  return page ? groupPage(item, page) : undefined;
}

/** Reads an opened collection (Spotify: the same pages the Music tab reads). */
export async function openMusicCollection(source: MusicSource, item: MusicItem, live?: () => boolean, progress?: (page: MusicPage) => void): Promise<MusicPage> {
  const rows = collectionRows(source, item);
  if (rows) return { items: rows };
  if (source === "youtubeMusic") {
    const asked = youtubeRequest("tracks", item);
    // A long playlist fills as it arrives.
    return asked ? fromYouTube(groupPage(item, await loadYouTubePage(asked, live,
      (part) => progress?.({ ...fromYouTube(groupPage(item, part)), loading: true })))) : { items: [] };
  }
  const request = spotifyRequest("tracks", item);
  if (!request) return { items: [] };
  return groupPage(item, await loadSpotifyPage(request));
}

// ---- YouTube Music: the pages the Music tab reads, as rows ----

function youtubeRequest(filter: SpotifyLibraryKind, item?: MusicItem): SpotifyRequest | undefined {
  const remote = item?.collection;
  if (item && (!remote || item.kind === "track")) return undefined;
  return { tab: "library", group: item && remote ? { kind: item.kind as "album" | "artist" | "playlist", remote } : undefined, query: "", filter,
    extraPage: 0, webCatalog: false, webLinked: false };
}
const fromYouTube = (page: MusicPage): MusicPage => ({ ...page, items: page.items.map(item => ({ ...item, youtube: true })) });

/** A YouTube Music Library list as last read (this session or the previous one). */
export function rememberedYouTubeLibrary(filter: SpotifyLibraryKind): MusicPage | undefined {
  const page = rememberedYouTubePage(spotifyPageKey(youtubeRequest(filter)!));
  return page ? fromYouTube(libraryPage(filter, page)) : undefined;
}

/** A YouTube Music Library list, whole: the service gives it in one answer. */
export async function youtubeLibrary(filter: SpotifyLibraryKind, live: () => boolean, progress?: (page: MusicPage) => void): Promise<MusicPage> {
  return fromYouTube(libraryPage(filter, await loadYouTubePage(youtubeRequest(filter)!, live, (part) => progress?.(fromYouTube(libraryPage(filter, part))))));
}

// ---- The Spotify Library lists, whole ----

function libraryPage(filter: SpotifyLibraryKind, page: SpotifyPage): MusicPage {
  const rows = page.value[filter] as (SpotifyRecentTrack | SpotifyCollection)[];
  return { items: rows.map(row => "uri" in row ? trackItem(row) : collectionItem(row)),
    loading: page.loading, incomplete: page.incomplete || page.partial };
}

/** A Spotify Library list as last read (this session or the previous one). */
export function rememberedSpotifyLibrary(filter: SpotifyLibraryKind): MusicPage | undefined {
  const request = spotifyRequest(filter);
  const page = request && rememberedSpotifyPage(spotifyPageKey(request));
  return page ? libraryPage(filter, page) : undefined;
}

/** The whole Spotify Library list (the saved tracks: all of them, newest first), as the Music
    tab reads it; `progress` gets the rows read so far, followed by those of the last visit. */
export async function spotifyLibrary(filter: SpotifyLibraryKind, live: () => boolean, progress?: (page: MusicPage) => void): Promise<MusicPage> {
  const request = spotifyRequest(filter)!;
  const remembered = rememberedSpotifyPage(spotifyPageKey(request));
  const page = await loadSpotifyPage(request, live, (part) => progress?.(libraryPage(filter, withRememberedRest(part, remembered, filter))));
  if (page.partial && !page.value[filter].length) throw new Error("spotify-library");
  return libraryPage(filter, withRememberedRest(page, remembered, filter));
}
