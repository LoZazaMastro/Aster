import { onProviderCatalogCleared, providerCatalogCacheEnabled } from "./providerCatalogCache";
import { useServiceLinks } from "./serviceLinks";
import { noteMusicSource } from "./musicLastSource";
import { notifyCardArt, spotifyPageKey, type CardArt, type SpotifyArtistRef, type SpotifyPage, type SpotifyRequest } from "./spotifyCatalog";
import type { SpotifyCatalog, SpotifyCollection, SpotifyLibraryKind, SpotifyRecentTrack } from "./spotifyConnect";
import { youtubeLibraryPaths, youtubeMusicBrowse, youtubeMusicConsent, youtubeMusicOpen, youtubeMusicPartial, youtubeMusicPlayer, youtubeMusicStatus, type YouTubeMusicItem } from "./youtubeMusic";

/* YouTube Music read into the shapes the Spotify tab draws, so both services share one tab:
   the same Home with its hero and shelves, the same Search, Library and collection pages. */

const SEPARATOR = /\s+[·•]\s+/;
const CLOCK = /^\d{1,2}(?::\d{2}){1,2}$/;
const LISTEN_AGAIN = "FEmusic_listen_again";
/** The Home is complete enough without the Explore shelves from this many shelves on. */
const HOME_SHELVES = 10;

/** Where a collection is read: the path the catalogue gave or, for one known only by id, the path that id has. */
export function youtubePath(kind: SpotifyCollection["kind"], id: string) {
  if (kind === "artist") return "/channel/" + encodeURIComponent(id);
  if (kind === "album" && id.startsWith("MPRE")) return "/browse/" + encodeURIComponent(id);
  return "/playlist?list=" + encodeURIComponent(id);
}

function parts(subtitle?: string | null) {
  return (subtitle ?? "").split(SEPARATOR).map((part) => part.trim()).filter(Boolean);
}

function seconds(item: YouTubeMusicItem) {
  if (item.more?.duration) return item.more.duration;
  const clock = parts(item.subtitle).find((part) => CLOCK.test(part));
  return clock ? clock.split(":").reduce((sum, part) => sum * 60 + Number(part), 0) : undefined;
}

function track(item: YouTubeMusicItem, page?: { album?: string; artist?: string; cover?: string }, number?: number): SpotifyRecentTrack {
  const named = parts(item.subtitle).filter((part) => !CLOCK.test(part));
  return {
    uri: item.path,
    title: item.title,
    // An album lists its tracks without their artist: it is the album's own.
    artist: item.more?.artist ?? (page?.album ? page.artist ?? "" : named[0] ?? ""),
    artists: item.more?.artist ? [{ id: item.more.artistId ?? "", name: item.more.artist.split(", ")[0] }] : undefined,
    album: item.more?.album ?? page?.album,
    albumId: item.more?.albumId,
    cover: item.art ?? page?.cover,
    duration: seconds(item),
    ...(page?.album && number ? { trackNumber: number } : {}),
  };
}

function collection(item: YouTubeMusicItem): SpotifyCollection {
  const kind = item.kind as SpotifyCollection["kind"];
  return {
    id: item.id, kind, title: item.title, path: item.path,
    artist: kind === "artist" ? undefined : item.more?.artist ?? (parts(item.subtitle).join(" · ") || undefined),
    artistId: item.more?.artistId,
    cover: (kind === "artist" ? item.portrait ?? item.art : item.art) ?? undefined,
  };
}

/** A track among the Home cards: drawn like a record, played when chosen. */
function trackCard(item: YouTubeMusicItem): SpotifyCollection {
  const song = track(item);
  return { id: item.id, kind: "album", title: item.title, artist: song.artist || undefined, artistId: item.more?.artistId, cover: item.art ?? undefined, track: song };
}

function sorted(items: YouTubeMusicItem[], page?: { album?: string; artist?: string; cover?: string }): SpotifyCatalog {
  const value: SpotifyCatalog = { tracks: [], albums: [], artists: [], playlists: [] };
  for (const item of items) {
    if (item.kind === "track") value.tracks.push(track(item, page, value.tracks.length + 1));
    else if (item.kind === "album") value.albums.push(collection(item));
    else if (item.kind === "artist") value.artists.push(collection(item));
    else if (item.kind === "playlist") value.playlists.push(collection(item));
  }
  return value;
}

/** The Home shelves in the order the service gives them. «Listen again» is the shelf of shortcuts. */
function shelves(items: YouTubeMusicItem[]): NonNullable<SpotifyCatalog["sections"]> {
  const sections = new Map<string, NonNullable<SpotifyCatalog["sections"]>[number]>();
  const seen = new Set<string>();
  for (const item of items) {
    const title = item.section?.trim();
    if (!title) continue;
    const key = item.kind + ":" + item.id;
    if (seen.has(key)) continue;
    seen.add(key);
    let section = sections.get(title);
    if (!section) sections.set(title, section = { id: "yt-" + title, title, shortcuts: item.more?.shelf === LISTEN_AGAIN, items: [] });
    section.items.push(item.kind === "track" ? trackCard(item) : collection(item));
  }
  const all = [...sections.values()];
  // One shelf of shortcuts at most, as the tab expects.
  let shortcuts = false;
  for (const section of all) { if (section.shortcuts && shortcuts) section.shortcuts = false; shortcuts ||= section.shortcuts; }
  return all;
}

const libraryKind: Record<SpotifyLibraryKind, YouTubeMusicItem["kind"]> = { tracks: "track", albums: "album", artists: "artist", playlists: "playlist" };

let generation = 0;
let consentWanted = false;
const FRESH = 60 * 60 * 1000;

/** A long list arrives in parts: each reading gives what has come so far, and `part` shows it meanwhile,
    as Spotify's Library lists do. */
async function wholeList(section: "home" | "library", from: string, live: () => boolean, part: (items: YouTubeMusicItem[]) => void) {
  let items = await browse(section, undefined, from);
  let still = 0;
  // The covers of a playlist's rows arrive after the rows themselves: a reading that brings some is not idle.
  const covers = (list: YouTubeMusicItem[]) => list.reduce((count, item) => count + (item.art && !item.art.includes("ytimg.com") ? 1 : 0), 0);
  for (let round = 0; round < 160 && still < 8 && youtubeMusicPartial(from) && live(); round++) {
    part(items);
    const next = await browse(section, undefined, from);
    still = next.length > items.length || covers(next) > covers(items) ? 0 : still + 1;
    if (next.length >= items.length) items = next;
  }
  return items;
}

async function browse(section: "home" | "library", query?: string, path?: string) {
  try {
    const items = await youtubeMusicBrowse(section, query, path);
    consentWanted = false;
    return items;
  } catch (error) {
    consentWanted = error === "youtube-music-consent";
    // Signed out meanwhile: the account is read again, and the tab goes with it.
    if (error === "youtube-music-not-connected") void youtubeMusicStatus().catch(() => {});
    throw error;
  }
}

/** Before reading again a page Google held back for its consent step, that step is shown. */
export async function retryYouTubePage() {
  if (!consentWanted) return;
  consentWanted = false;
  await youtubeMusicConsent().catch(() => false);
}

export async function loadYouTubePage(request: SpotifyRequest, isLive: () => boolean = () => true, onProgress?: (page: SpotifyPage) => void): Promise<SpotifyPage> {
  const started = generation;
  const live = () => started === generation && isLive();
  const { tab, group, query, filter } = request;
  // Andrea, 24 Dec: Home and what it opens were read again at every visit. What was read less than an hour
  // ago is the page; the saved library and a search are always read.
  if (group || tab === "home") {
    const kept = stored()[spotifyPageKey(request)];
    const filled = kept && (group ? kept.page.value.tracks.length + kept.page.value.albums.length + kept.page.value.playlists.length > 0 : !!kept.page.value.sections?.length);
    if (kept && filled && !kept.page.incomplete && Date.now() - kept.at < FRESH) return kept.page;
  }
  let value: SpotifyCatalog = { tracks: [], albums: [], artists: [], playlists: [] };
  let incomplete = false;
  if (group) {
    const remote = group.remote;
    const from = remote.path ?? youtubePath(group.kind, remote.id);
    const album = group.kind === "album";
    const artist = group.kind === "artist";
    const shown = (items: YouTubeMusicItem[]) => {
      const value = sorted(items, album ? { album: remote.title, artist: remote.artist, cover: remote.cover } : undefined);
      // The page's own description and pictures come with each of its rows.
      const lead = items.find((item) => item.description || item.background || item.portrait);
      value.detail = {
        id: remote.id, kind: group.kind, title: remote.title,
        description: lead?.description ?? undefined,
        // Only an artist has a wide header picture; a record's cover is never stretched across the page.
        background: artist ? lead?.background ?? undefined : undefined,
        cover: artist ? lead?.portrait ?? undefined : undefined,
      };
      return value;
    };
    value = shown(await wholeList("home", from, live, (items) => onProgress?.({ value: shown(items), more: false, partial: false, loading: true })));
    incomplete = youtubeMusicPartial(from);
  } else if (tab === "search") {
    value = sorted(await browse("home", query));
  } else if (tab === "library") {
    const kind = libraryKind[filter];
    const listed = (items: YouTubeMusicItem[]): SpotifyCatalog => ({ ...value, [filter]: sorted(items.filter((item) => item.kind === kind))[filter] });
    const from = youtubeLibraryPaths[kind];
    const items = !from ? await browse("library") : await wholeList("library", from, live,(items) => onProgress?.({ value: listed(items), more: false, partial: false, loading: true }));
    incomplete = youtubeMusicPartial(youtubeLibraryPaths[kind]);
    value = listed(items);
  } else {
    const home = await browse("home");
    value.sections = shelves(home);
    if (value.sections.length < HOME_SHELVES && live()) {
      if (value.sections.length) onProgress?.({ value, more: false, partial: false, loading: true });
      // New releases, charts and moods, after the shelves made for the listener.
      const explore = await browse("home", undefined, "/explore").catch(() => [] as YouTubeMusicItem[]);
      if (explore.length) value = { ...value, sections: shelves([...home, ...explore]) };
    }
    if (!value.sections?.length) throw new Error("youtube-music-content");
  }
  if (started !== generation) throw new Error("YouTube Music session changed");
  const page: SpotifyPage = { value, more: false, partial: false, ...(incomplete ? { incomplete } : {}) };
  remember(spotifyPageKey(request), page);
  return page;
}

// ---- The previous session's pages ----

const SESSION_KEY = "aster.music.session.v1.youtubeMusic";
const MAX_PAGES = 24;
const MAX_BYTES = 900_000;
type Stored = Record<string, { at: number; page: SpotifyPage }>;
let memory: Stored | undefined;
let saveTimer = 0;

function stored(): Stored {
  if (memory) return memory;
  memory = {};
  if (!providerCatalogCacheEnabled("youtubeMusic")) return memory;
  try {
    const data: unknown = JSON.parse(localStorage.getItem(SESSION_KEY) || "{}");
    if (data && typeof data === "object" && !Array.isArray(data)) memory = data as Stored;
  } catch { /* A damaged entry is just a first visit. */ }
  return memory;
}

/** The page as it was last shown, in this session or a previous one. */
export function rememberedYouTubePage(key: string): SpotifyPage | undefined {
  return stored()[key]?.page;
}

function remember(key: string, page: SpotifyPage) {
  if (!providerCatalogCacheEnabled("youtubeMusic")) return;
  stored()[key] = { at: Date.now(), page };
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    const newest = Object.entries(stored()).sort((a, b) => b[1].at - a[1].at).slice(0, MAX_PAGES);
    let json = JSON.stringify(Object.fromEntries(newest));
    while (json.length > MAX_BYTES && newest.length) {
      newest.pop();
      json = JSON.stringify(Object.fromEntries(newest));
    }
    memory = Object.fromEntries(newest);
    try { localStorage.setItem(SESSION_KEY, json); }
    catch { try { localStorage.removeItem(SESSION_KEY); } catch { /* Storage is unavailable. */ } }
  }, 400);
}

onProviderCatalogCleared((provider) => {
  if (provider !== "youtubeMusic") return;
  generation++;
  headers.clear();
  headerQueue.length = 0;
  memory = {};
  window.clearTimeout(saveTimer);
});

// ---- Header pictures ----
/* The wide picture behind a card and behind a page, as the Spotify tab draws it: an artist's own header,
   which a record borrows from its artist. Read from the artist's page (the same answer that opens it,
   kept), only for the cards near the selection. */

const NO_PICTURES: CardArt = {};
const CHANNEL = /^UC[\w-]{22}$/;
const headers = new Map<string, CardArt>();
const headerQueue: string[] = [];
let readingHeaders = false;

/** The pictures of a card besides its cover; `undefined` while an artist's are still being read. */
export function youtubeCardPictures(key: string): CardArt | undefined {
  if (!key.startsWith("artist:")) return NO_PICTURES;
  return headers.get(key) ?? (CHANNEL.test(key.slice(7)) ? undefined : NO_PICTURES);
}

async function readHeaders() {
  if (readingHeaders) return;
  readingHeaders = true;
  try {
    // The last one asked for is the card under the selection.
    for (let id = headerQueue.pop(); id; id = headerQueue.pop()) {
      const started = generation;
      const items = await youtubeMusicBrowse("home", undefined, "/browse/" + id).catch(() => null);
      if (started !== generation) continue;
      const lead = items?.find((item) => item.background || item.portrait);
      // An artist without a header picture answers with the portrait twice: that is not a banner.
      const banner = lead?.background && lead.background !== lead.portrait ? lead.background : undefined;
      headers.set("artist:" + id, { banner, square: lead?.portrait ?? undefined });
      notifyCardArt();
    }
  } finally { readingHeaders = false; }
}

export function requestYouTubeArtistHeaders(artists: SpotifyArtistRef[]) {
  for (const { id } of [...artists].reverse()) {
    if (id && CHANNEL.test(id) && !headers.has("artist:" + id) && !headerQueue.includes(id)) headerQueue.push(id);
  }
  if (headerQueue.length > 12) headerQueue.splice(0, headerQueue.length - 12);
  void readHeaders();
}

export function requestYouTubeCardArt(cards: { kind: string; id: string }[]) {
  requestYouTubeArtistHeaders(cards.filter((card) => card.kind === "artist").slice(0, 6).map(({ id }) => ({ id })));
}

// ---- Playing ----

const QUEUE_LIMIT = 2500;
let choice = 0;

/** `shuffle`: «Shuffle play» (true) and «Play all» (false) set the order; left out, the one in force stays. */
export async function playYouTubeSelection(tracks: SpotifyRecentTrack[], selected: SpotifyRecentTrack, _first?: boolean, shuffle?: boolean) {
  const mine = ++choice;
  const at = Math.max(0, tracks.indexOf(selected));
  // A very long list is queued around the chosen track.
  const from = tracks.length > QUEUE_LIMIT ? Math.max(0, Math.min(at - 100, tracks.length - QUEUE_LIMIT)) : 0;
  const queue = (tracks.includes(selected) ? tracks : [selected, ...tracks]).slice(from, from + QUEUE_LIMIT);
  await youtubeMusicOpen(selected.uri, queue.map((item): YouTubeMusicItem => ({
    id: new URLSearchParams(item.uri.split("?")[1] ?? "").get("v") ?? item.uri,
    kind: "track", title: item.title, subtitle: item.artist || null, art: item.cover ?? null, path: item.uri,
  })));
  noteMusicSource("youtubeMusic");
  if (mine === choice && shuffle !== undefined) await youtubeMusicPlayer({ shuffle }).catch(() => null);
}

// ---- Loading ahead of the tab ----

let watching = false;
/** Reads the Home whenever YouTube Music becomes linked, a little after, so the tab opens complete. */
export function watchYouTubeMusicSession() {
  if (watching) return;
  watching = true;
  let linked = false;
  let timer = 0;
  const check = () => {
    const now = useServiceLinks.getState().youtubeMusic;
    if (now && !linked) {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (!useServiceLinks.getState().youtubeMusic) return;
        void loadYouTubePage({ tab: "home", query: "", filter: "playlists", extraPage: 0, webCatalog: false, webLinked: false }).catch(() => undefined);
      }, 8000);
    }
    if (!now) window.clearTimeout(timer);
    linked = now;
  };
  useServiceLinks.subscribe(check);
  check();
}
