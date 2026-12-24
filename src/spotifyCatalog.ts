import { onProviderCatalogCleared, providerCatalogCacheEnabled } from "./providerCatalogCache";
import { useServiceLinks } from "./serviceLinks";
import {
  spotifyFullImage, spotifyLargeImage, spotifyProfileDetailPage, spotifyProfileDetails, spotifyProfileHome, spotifyProfilePage,
  spotifyProfileSearch, spotifyWebCatalog, spotifyCardArt, webCatalogHasRows, type SpotifyCatalog, type SpotifyCollection, type SpotifyLibraryKind, type SpotifyRecentTrack,
} from "./spotifyConnect";

/* What the Spotify tab shows, kept from one session to the next. The tab draws the last
   known page at once (no loading state) and refreshes it in the background; the Home and
   the Library start loading as soon as Spotify is linked, before the tab is opened. */

export type SpotifyTabId = "home" | "library" | "search";
export type SpotifyRequest = {
  tab: SpotifyTabId;
  group?: { kind: "album" | "artist" | "playlist"; remote: SpotifyCollection };
  query: string;
  filter: SpotifyLibraryKind;
  extraPage: number;
  /** Browsing through the signed-in web page rather than the Web API profile. */
  webCatalog: boolean;
  webLinked: boolean;
};
/** `loading`: more of a library list is still arriving (the rows so far, in order).
    `incomplete`: the list could not be read to its end; shown, but never kept. */
export type SpotifyPage = { value: SpotifyCatalog; more: boolean; partial: boolean; loading?: boolean; incomplete?: boolean };

const catalogKinds = ["tracks", "albums", "artists", "playlists"] as const;
/** The Home shelves of the Web API profile; their titles are translated when shown. */
export const PROFILE_HOME_TITLES: Record<string, string> = { made: "Made for you", mixes: "Your top mixes" };

/** The Library lists are read whole (every page, in the background): only other pages take
    `extraPage` into account. */
export function spotifyPageKey(request: Pick<SpotifyRequest, "tab" | "group" | "query" | "filter" | "extraPage" | "webCatalog">) {
  const group = request.group ? request.group.kind + ":" + request.group.remote.id : null;
  const libraryList = request.tab === "library" && !group;
  return JSON.stringify([request.tab, request.query, request.tab === "library" ? request.filter : "", group, libraryList ? 0 : request.extraPage, request.webCatalog]);
}

const itemKey = (item: SpotifyRecentTrack | SpotifyCollection) => "uri" in item ? item.uri : item.kind + ":" + item.id;

/** The saved tracks, most recently saved first (as Spotify lists them). When a date is missing
    for any track, the order the source gave is kept as it is. */
export function newestSavedFirst(tracks: SpotifyRecentTrack[]): SpotifyRecentTrack[] {
  if (!tracks.length || tracks.some((track) => !track.addedAt || Number.isNaN(Date.parse(track.addedAt)))) return tracks;
  return tracks.map((track, index) => ({ track, index, at: Date.parse(track.addedAt!) }))
    .sort((a, b) => b.at - a.at || a.index - b.index).map(({ track }) => track);
}

/**
 * A Library list while its fresh copy is still arriving: the rows read so far, then the rows
 * the previous visit had and that have not been read again yet. The list never gets shorter
 * while it loads, and the saved tracks stay newest first.
 */
export function withRememberedRest(fresh: SpotifyPage, remembered: SpotifyPage | undefined, filter: SpotifyLibraryKind): SpotifyPage {
  if (!remembered || !(fresh.loading || fresh.incomplete)) return fresh;
  const seen = new Set(fresh.value[filter].map(itemKey));
  const rest = (remembered.value[filter] as (SpotifyRecentTrack | SpotifyCollection)[]).filter((item) => !seen.has(itemKey(item)));
  if (!rest.length) return fresh;
  const merged = [...fresh.value[filter], ...rest];
  return { ...fresh, value: { ...fresh.value, [filter]: filter === "tracks" ? newestSavedFirst(merged as SpotifyRecentTrack[]) : merged } };
}

/** Every page of a Library list of the Web API profile, one after the other. */
async function profileLibrary(kind: SpotifyLibraryKind, live: () => boolean, progress: (items: (SpotifyRecentTrack | SpotifyCollection)[]) => void) {
  const items = new Map<string, SpotifyRecentTrack | SpotifyCollection>();
  const cursors = new Set<string>();
  let offset = 0;
  let after: string | undefined;
  for (;;) {
    let result: Awaited<ReturnType<typeof spotifyProfilePage>>;
    let attempt = 0;
    for (;;) {
      if (!live()) return { items: [...items.values()], complete: false };
      try { result = await spotifyProfilePage(kind, offset, after); break; }
      catch (error) {
        // A long library can meet Spotify's rate limit: wait and ask the same page again.
        if (String(error).includes("rate") && attempt++ < 4 && live()) { await new Promise((resolve) => window.setTimeout(resolve, 1500 * attempt)); continue; }
        if (!items.size) throw error;
        return { items: [...items.values()], complete: false, failed: true };
      }
    }
    for (const item of result.items) if (!items.has(itemKey(item))) items.set(itemKey(item), item);
    if (result.incomplete || (result.after && cursors.has(result.after) && result.next)) {
      return { items: [...items.values()], complete: false, failed: true };
    }
    if (!result.next) return { items: [...items.values()], complete: true };
    if (result.after) cursors.add(result.after);
    progress([...items.values()]);
    offset = result.offset;
    after = result.after;
  }
}

let catalogGeneration = 0;
export async function loadSpotifyPage(request: SpotifyRequest, isLive: () => boolean = () => true, onProgress?: (page: SpotifyPage) => void): Promise<SpotifyPage> {
  const generation = catalogGeneration;
  const live = () => generation === catalogGeneration && isLive();
  const { tab, group, query, filter, extraPage, webCatalog, webLinked } = request;
  let value: SpotifyCatalog = { tracks: [], albums: [], artists: [], playlists: [] };
  let more = false;
  let partial = false;
  let incomplete = false;
  const libraryList = tab === "library" && !group;
  const libraryOnly = (catalog: SpotifyCatalog): SpotifyCatalog => {
    let only = catalog;
    for (const kind of catalogKinds) if (kind !== filter) only = { ...only, [kind]: [] };
    return filter === "tracks" ? { ...only, tracks: newestSavedFirst(only.tracks) } : only;
  };
  if (webCatalog || (webLinked && tab === "home" && !group)) {
    const progress = libraryList && onProgress
      ? (catalog: SpotifyCatalog) => { if (live()) onProgress({ value: libraryOnly(catalog), more: false, partial: false, loading: true }); }
      : undefined;
    const kept = libraryList && filter === "tracks" ? rememberedSpotifyPage(spotifyPageKey(request)) : undefined;
    const known = kept?.value.tracks.map((track) => track.uri);
    const webKind = group?.kind ?? tab;
    const webId = group?.remote.id ?? (tab === "search" ? query : tab === "library" ? (filter === "tracks" ? "tracks" : "all") : "");
    let web = await spotifyWebCatalog(webKind, webId, progress, known);
    // Nothing found: read once more before saying so, since a hidden page that had not drawn
    // its list yet answers the same as an empty one. A search may really find nothing.
    if (tab !== "search" && !webCatalogHasRows(webKind, webId, web) && live()) {
      await new Promise((resolve) => window.setTimeout(resolve, 1500));
      if (live()) web = await spotifyWebCatalog(webKind, webId, progress, known);
    }
    // Still empty: shown as empty, but never kept, so the next visit asks again.
    const emptyReading = tab !== "search" && !webCatalogHasRows(webKind, webId, web);
    incomplete = !!web.incomplete || emptyReading;
    const { incomplete: _, continuesKnown, ...catalog } = web;
    value = libraryList ? libraryOnly(catalog) : catalog;
    // Read down to the saved tracks already kept: the rest of the list is those, unchanged.
    if (continuesKnown && kept) value = withKnownRest(value, kept.value.tracks);
    else if (continuesKnown) incomplete = true;
    // A Library list read empty while Aster knows it full: the page had not drawn it. Shown with
    // the rows known, never kept in their place (Andrea, 17 Dec: the lists came up empty).
    const before = libraryList ? rememberedSpotifyPage(spotifyPageKey(request)) : undefined;
    if (libraryList && !value[filter].length && before?.value[filter].length) incomplete = true;
  } else if (group?.remote) {
    const detail = await spotifyProfileDetails(group.remote);
    incomplete = !!detail.incomplete;
    value.detail = detail.collection;
    value.tracks = detail.tracks;
    value.albums = detail.albums;
    let offset = group.kind === "artist" ? detail.nextAlbumOffset : detail.nextTrackOffset;
    for (let index = 0; index < extraPage && offset != null && live(); index++) {
      const page = await spotifyProfileDetailPage(group.remote, offset);
      incomplete = page.incomplete;
      value.tracks.push(...page.tracks);
      value.albums.push(...page.albums);
      offset = page.next;
    }
    more = offset != null;
  } else if (tab === "home") {
    const shelves = await spotifyProfileHome();
    value.sections = [
      { id: "made", title: PROFILE_HOME_TITLES.made, shortcuts: false, items: shelves.made },
      { id: "mixes", title: PROFILE_HOME_TITLES.mixes, shortcuts: false, items: shelves.mixes },
    ].filter(section => section.items.length);
    partial = shelves.partial;
  } else if (tab === "search") {
    for (let i = 0; i <= extraPage && live(); i++) {
      const page = await spotifyProfileSearch(query, 10 * i);
      for (const kind of catalogKinds) value = { ...value, [kind]: [...value[kind], ...page[kind]] };
      more = page.next;
      if (!more) break;
    }
  } else {
    // The whole Library list, page after page, shown as it arrives: no cap, no "Show more".
    const fill = (items: (SpotifyRecentTrack | SpotifyCollection)[]) => libraryOnly({ ...value, [filter]: items });
    try {
      const result = await profileLibrary(filter, live, (items) => { if (live()) onProgress?.({ value: fill(items), more: false, partial: false, loading: true }); });
      value = fill(result.items);
      // Interrupted (the user left the list) or failed half-way: never kept as the whole list.
      incomplete = !result.complete;
      partial = "failed" in result;
    } catch {
      partial = true;
    }
  }
  if (generation !== catalogGeneration) throw new Error("Spotify session changed");
  const page: SpotifyPage = { value, more, partial, ...(incomplete ? { incomplete } : {}) };
  const key = spotifyPageKey(request);
  if (!partial && !incomplete) rememberSpotifyPage(key, page);
  // A Library list read only in part is kept too, with the rows of the previous reading after
  // it, so that the next session shows it at once; it is read again from the top all the same.
  else if (libraryList && !partial && value[filter].length) rememberSpotifyPage(key, withRememberedRest(page, rememberedSpotifyPage(key), filter));
  return page;
}

/** The saved tracks read from the top, then the kept ones after them that were not read again
    (a track saved again moved to the top and is listed once, there). */
export function withKnownRest(value: SpotifyCatalog, known: SpotifyRecentTrack[]): SpotifyCatalog {
  const read = new Set(value.tracks.map((track) => track.uri));
  return { ...value, tracks: [...value.tracks, ...known.filter((track) => !read.has(track.uri))] };
}

// ---- The previous session's pages ----

export const SPOTIFY_SESSION_KEY = "aster.music.session.v1.spotify";
const MAX_PAGES = 24;
const MAX_BYTES = 1_200_000;
type Stored = Record<string, { at: number; page: SpotifyPage }>;
let memory: Stored | undefined;

/* Point 27: Spotify's DJ is a hosted radio, not a playlist. Pages saved before 19 Dec still hold it, and
   one is shown whenever a fresh read is partial (offline, a rate limit). It leaves them as they are read back. */
const SPOTIFY_DJ = "37i9dQZF1EYkqdzj48dyYq";
const notDj = (item: SpotifyCollection) => !(item.kind === "playlist" && item.id === SPOTIFY_DJ);
function withoutDj(page: SpotifyPage): SpotifyPage {
  const value = page?.value;
  if (!value) return page;
  return { ...page, value: {
    ...value,
    playlists: (value.playlists ?? []).filter(notDj),
    ...(value.sections ? { sections: value.sections.map((section) => ({ ...section, items: (section.items ?? []).filter(notDj) })) } : {}),
  } };
}

function stored(): Stored {
  if (memory) return memory;
  memory = {};
  if (!providerCatalogCacheEnabled("spotify")) return memory;
  try {
    const data: unknown = JSON.parse(localStorage.getItem(SPOTIFY_SESSION_KEY) || "{}");
    if (data && typeof data === "object" && !Array.isArray(data)) {
      memory = Object.fromEntries(Object.entries(data as Stored).map(([key, entry]) => [key, { ...entry, page: withoutDj(entry?.page) }]));
    }
  } catch { /* A damaged entry is just a first visit. */ }
  return memory;
}

/** The page as it was last shown, in this session or a previous one. */
export function rememberedSpotifyPage(key: string): SpotifyPage | undefined {
  return stored()[key]?.page;
}

/** A whole Library list: kept between sessions even beyond the budget of the other pages. */
function libraryListKey(key: string) {
  try { const [tab, , , group] = JSON.parse(key) as unknown[]; return tab === "library" && group == null; }
  catch { return false; }
}

let saveTimer = 0;
function rememberSpotifyPage(key: string, page: SpotifyPage) {
  if (!providerCatalogCacheEnabled("spotify")) return;
  const all = stored();
  all[key] = { at: Date.now(), page };
  // Written once things settle, oldest pages out first, within a fixed budget. A Library list
  // is kept whole or not at all: a shorter copy would cut the list the next session shows.
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    const newest = Object.entries(stored()).sort((a, b) => b[1].at - a[1].at);
    const lists = newest.filter(([key]) => libraryListKey(key));
    const others = newest.filter(([key]) => !libraryListKey(key)).slice(0, MAX_PAGES);
    let json = JSON.stringify(Object.fromEntries([...lists, ...others]));
    while (json.length > MAX_BYTES + JSON.stringify(Object.fromEntries(lists)).length && others.length) {
      others.pop();
      json = JSON.stringify(Object.fromEntries([...lists, ...others]));
    }
    memory = Object.fromEntries([...lists, ...others]);
    // Storage full: the other pages go first, then the oldest lists.
    for (;;) {
      try { localStorage.setItem(SPOTIFY_SESSION_KEY, JSON.stringify(Object.fromEntries([...lists, ...others]))); return; }
      catch { /* Storage is full or unavailable. */ }
      if (others.length) others.pop(); else if (lists.length) lists.pop(); else break;
    }
    try { localStorage.removeItem(SPOTIFY_SESSION_KEY); } catch { /* Storage is unavailable. */ }
  }, 400);
}

/** Forgets every remembered page (sign-out, another account, cache turned off). */
onProviderCatalogCleared((provider) => {
  if (provider !== "spotify") return;
  catalogGeneration++;
  memory = {};
  window.clearTimeout(saveTimer);
});

// ---- Loading ahead of the tab ----

const warm = new Set<string>();
function warmPicture(url?: string | null) {
  if (!url || warm.has(url)) return;
  warm.add(url);
  const image = new Image();
  image.decoding = "async";
  image.src = url;
}

/** The Home and the Library playlists, with the Home's first pictures, fetched in the
    background so the tab opens complete. */
export async function prefetchSpotify() {
  const { spotifyWeb, spotifyProfile } = useServiceLinks.getState();
  if (!spotifyWeb && !spotifyProfile) return;
  const webCatalog = spotifyWeb && !spotifyProfile;
  const base = { query: "", extraPage: 0, webCatalog, webLinked: spotifyWeb, filter: "playlists" as const };
  const home = await loadSpotifyPage({ ...base, tab: "home" }).catch(() => undefined);
  const sections = home?.value.sections ?? [];
  const first = sections.find(section => section.items.length > 1);
  requestCardArt(sections.flatMap(section => section.items));
  if (first) {
    // The first row shows its covers; the hero's picture follows its visual identity.
    for (const item of first.items.slice(0, 8)) warmPicture(spotifyLargeImage(item.cover));
    const hero = first.items[0];
    if (hero) {
      // An album's hero borrows its artist's header picture: ask for it too.
      requestArtistHeaders(heroArtists(hero));
      const warmHero = () => {
        const pictures = spotifyHeroPictures(hero);
        if (!pictures.images) return false;
        warmPicture(pictures.images[0]);
        return true;
      };
      if (!warmHero()) { const stop = subscribeCardArt(() => { if (warmHero()) stop(); }); }
    }
  }
  await loadSpotifyPage({ ...base, tab: "library" }).catch(() => undefined);
}

let watching = false;
/** Prefetches whenever Spotify becomes linked: at start-up with a saved sign-in, and right
    after signing in from the onboarding or the account settings. */
export function watchSpotifySession() {
  if (watching) return;
  watching = true;
  let linked = false;
  const check = () => {
    const { spotifyWeb, spotifyProfile } = useServiceLinks.getState();
    const now = spotifyWeb || spotifyProfile;
    if (now && !linked) void prefetchSpotify();
    linked = now;
  };
  useServiceLinks.subscribe(check);
  check();
}

// ---- The Home hero's pictures ----
/* Spot5 draws the selected card's wide banner across the top of its Home, or, without one,
   the card's large picture. Spotify keeps both in each card's visual identity; they are asked
   for once per card, kept between sessions, and the hero waits for the answer (with the
   loading waves) instead of showing a picture it would then replace. */

/** `at`: when Spotify answered that the card has no pictures; asked again after a while,
    since editorial playlists gain their header pictures later. */
export type CardArt = { square?: string; banner?: string; at?: number };
/* v2: v1 also kept, as "no pictures", the cards Spotify could not be asked about (before its
   session was ready, or after a timeout), so their headers never showed; v1 is dropped. */
const CARD_ART_KEY = "aster.music.cardart.v2.spotify";
const EMPTY_CARD_ART_TTL = 12 * 60 * 60 * 1000;
/* Andrea, 19 Dec: a playlist changes its face (Daily Mix and the other mixes every day, a cover the
   owner uploads): its cover and background are asked for again after a few hours, never kept for good. */
const PLAYLIST_ART_TTL = 4 * 60 * 60 * 1000;
let cardArt: Map<string, CardArt> | undefined;
const cardArtWaiting = new Set<string>();
const cardArtListeners = new Set<() => void>();
let cardArtVersion = 0;

function cardArtStore() {
  if (cardArt) return cardArt;
  cardArt = new Map();
  try {
    localStorage.removeItem("aster.music.cardart.v1.spotify");
    const data: unknown = JSON.parse(localStorage.getItem(CARD_ART_KEY) || "[]");
    if (Array.isArray(data)) for (const [key, value] of data) cardArt.set(key, value);
  } catch { /* A damaged entry only costs a request. */ }
  return cardArt;
}
let cardArtSave = 0;
function publishCardArt() {
  cardArtVersion++;
  cardArtListeners.forEach((listener) => listener());
  window.clearTimeout(cardArtSave);
  cardArtSave = window.setTimeout(() => {
    try { localStorage.setItem(CARD_ART_KEY, JSON.stringify([...cardArtStore()].slice(-400))); } catch { /* Storage is full. */ }
  }, 500);
}
onProviderCatalogCleared((provider) => {
  if (provider !== "spotify") return;
  window.clearTimeout(cardArtSave);
  window.clearTimeout(cardArtRetryTimer);
  cardArtRetryTimer = 0;
  cardArtWaiting.clear();
  cardArtAttempts.clear();
  cardArtRetry.clear();
  cardArt = new Map();
  try { localStorage.removeItem(CARD_ART_KEY); } catch { /* Storage is unavailable. */ }
});

/** The pictures of a card, or `undefined` while they are not known yet. */
export function spotifyCardPictures(key: string): CardArt | undefined {
  return cardArtStore().get(key);
}

/** A saved activity card may still contain the last track's album art. */
export function playlistCover(card?: string | null, identity?: string | null, byId = false) {
  return card && (byId || !/\/image\/ab6761/i.test(card)) ? card : identity || undefined;
}

export function subscribeCardArt(listener: () => void) {
  cardArtListeners.add(listener);
  return () => { cardArtListeners.delete(listener); };
}
export const cardArtRevision = () => cardArtVersion;
/** Pictures kept elsewhere (another service's) have changed: the pages that draw them look again. */
export function notifyCardArt() {
  cardArtVersion++;
  cardArtListeners.forEach((listener) => listener());
}

/* Cards Spotify could not be asked about yet: asked again with a growing pause (2 s up to a
   minute). Their hero shows the card's own cover meanwhile, never nothing. */
const cardArtAttempts = new Map<string, number>();
const cardArtRetry = new Map<string, { kind: string; id: string }>();
let cardArtRetryTimer = 0;
function retryCardArtLater(cards: [string, string][]) {
  let delay = 60_000;
  for (const [kind, id] of cards) {
    const key = kind + ":" + id;
    const attempt = (cardArtAttempts.get(key) ?? 0) + 1;
    cardArtAttempts.set(key, attempt);
    cardArtRetry.set(key, { kind, id });
    delay = Math.min(delay, Math.min(60_000, 2000 * 2 ** (attempt - 1)));
  }
  if (cardArtRetryTimer) return;
  cardArtRetryTimer = window.setTimeout(() => {
    cardArtRetryTimer = 0;
    const again = [...cardArtRetry.values()];
    cardArtRetry.clear();
    requestCardArt(again);
  }, delay);
}

/** Whether the card's pictures are worth asking for: unknown, or "none" from long ago. */
function cardArtWanted(store: Map<string, CardArt>, key: string) {
  if (cardArtWaiting.has(key)) return false;
  const known = store.get(key);
  if (!known) return true;
  const age = known.at ? Date.now() - known.at : Infinity;
  if (key.startsWith("playlist:")) return age > PLAYLIST_ART_TTL;
  return !known.square && !known.banner && age > EMPTY_CARD_ART_TTL;
}

/** Asks Spotify for the cards whose pictures are not known yet. */
export function requestCardArt(cards: { kind: string; id: string }[]) {
  const store = cardArtStore();
  const missing = [...new Map(cards.map(({ kind, id }) => [kind + ":" + id, [kind, id] as [string, string]])).values()]
    .filter(([kind, id]) => cardArtWanted(store, kind + ":" + id));
  for (let start = 0; start < missing.length; start += 48) {
    const batch = missing.slice(start, start + 48);
    batch.forEach(([kind, id]) => cardArtWaiting.add(kind + ":" + id));
    void spotifyCardArt(batch).catch(() => null).then((answer) => {
      if (store !== cardArt) return;
      const unanswered: [string, string][] = [];
      let changed = false;
      for (const [kind, id] of batch) {
        const key = kind + ":" + id;
        cardArtWaiting.delete(key);
        const art = answer?.[key];
        // Not asked (no session yet, a timeout): kept unknown and asked again, never
        // remembered as a card without pictures.
        if (!art) { unanswered.push([kind, id]); continue; }
        const [square, banner] = art;
        cardArtAttempts.delete(key);
        const fresh = !square && !banner || kind === "playlist";
        store.set(key, { square: square ?? undefined, banner: banner ?? undefined, ...(fresh ? { at: Date.now() } : {}) });
        changed = true;
      }
      if (changed) publishCardArt();
      if (unanswered.length) retryCardArtLater(unanswered);
    });
  }
}

/** The pictures for the hero, sharpest first, and whether they are a wide banner. `null`
    while the card's visual identity (or that of the artist it borrows a header from) has
    not answered. An album shows its artist's header picture; a playlist without a header
    of its own shows the header of the first of its artists that has one (known once the
    playlist was opened); only without any, the card's own large picture. */
export function spotifyHeroPictures(card: { kind: string; id: string; cover?: string | null; coverById?: boolean; artistId?: string; artist?: string }, custom?: { background?: string; portrait?: string },
  customHeader?: (name: string) => string | undefined, known: (key: string) => CardArt | undefined = spotifyCardPictures): { images: string[] | null; wide: boolean } {
  if (custom?.background) return { images: [custom.background], wide: true };
  const art = known(card.kind + ":" + card.id);
  if (!art) return { images: null, wide: false };
  const cardCover = card.kind === "playlist" ? playlistCover(card.cover, art.square, card.coverById) : card.cover;
  if (art.banner) return { images: [...new Set([art.banner, ...spotifyFullImage(cardCover)])], wide: true };
  if (card.kind !== "artist") {
    const borrowed = firstArtistHeader(heroArtists(card), customHeader, known);
    if (!borrowed.settled) return { images: null, wide: false };
    if (borrowed.url) return { images: spotifyFullImage(borrowed.url), wide: true };
  }
  const cover = custom?.portrait ?? cardCover;
  // A playlist's cover just read from Spotify comes before the picture remembered for it, which can be old.
  const square = card.kind === "album" ? spotifyFullImage(cover)
    : card.kind === "playlist" ? [spotifyLargeImage(cover), cover, art.square] : [art.square, spotifyLargeImage(cover), cover];
  return { images: [...new Set(square.filter((url): url is string => !!url))], wide: false };
}

/** The artists a Home card can borrow a header picture from: an album's own artist, then
    those its page showed when it was last opened. */
export function heroArtists(card: { kind: string; id: string; artistId?: string; artist?: string }): SpotifyArtistRef[] {
  if (card.kind === "artist") return [];
  const lead = card.kind === "album" && (card.artistId || card.artist) ? [{ id: card.artistId, name: card.artist?.split(", ")[0] }] : [];
  return pageArtists(lead, [{ artists: rememberedPageArtists(card.kind + ":" + card.id) }]);
}

// ---- The artists of the pages already opened ----
/* A playlist's artists are only known once its page has been read. They are kept (a few per
   page, between sessions) so the Home can show the same header picture as the page. */
const PAGE_ARTISTS_KEY = "aster.music.pageartists.v1.spotify";
let pageArtistStore: Map<string, SpotifyArtistRef[]> | undefined;
function pageArtistMap() {
  if (pageArtistStore) return pageArtistStore;
  pageArtistStore = new Map();
  try {
    const data: unknown = JSON.parse(localStorage.getItem(PAGE_ARTISTS_KEY) || "[]");
    if (Array.isArray(data)) for (const [key, value] of data) if (Array.isArray(value)) pageArtistStore.set(key, value);
  } catch { /* A damaged entry only costs the borrowed picture until the page is opened again. */ }
  return pageArtistStore;
}
let pageArtistSave = 0;
/** Remembers the artists of a page that was read. */
export function rememberPageArtists(key: string, artists: SpotifyArtistRef[]) {
  const store = pageArtistMap();
  const value = artists.slice(0, 6).map(({ id, name }) => ({ id, name }));
  if (JSON.stringify(store.get(key) ?? []) === JSON.stringify(value)) return;
  store.delete(key);
  store.set(key, value);
  cardArtVersion++;
  cardArtListeners.forEach((listener) => listener());
  window.clearTimeout(pageArtistSave);
  pageArtistSave = window.setTimeout(() => {
    try { localStorage.setItem(PAGE_ARTISTS_KEY, JSON.stringify([...pageArtistMap()].slice(-300))); } catch { /* Storage is full. */ }
  }, 500);
}
function rememberedPageArtists(key: string): SpotifyArtistRef[] {
  return pageArtistMap().get(key) ?? [];
}
onProviderCatalogCleared((provider) => {
  if (provider !== "spotify") return;
  window.clearTimeout(pageArtistSave);
  pageArtistStore = new Map();
  try { localStorage.removeItem(PAGE_ARTISTS_KEY); } catch { /* Storage is unavailable. */ }
});

/** An artist credited on a page: its Spotify id (for its visual identity) and its name (for
    the picture the user chose for it). */
export type SpotifyArtistRef = { id?: string; name?: string };

/** The artists of a page in the order they appear, without repeats and at most `limit`: the
    first credited artist of the first track first. */
export function pageArtists(lead: SpotifyArtistRef[], tracks: { artists?: SpotifyArtistRef[] }[], limit = 6): SpotifyArtistRef[] {
  const seen = new Set<string>();
  const result: SpotifyArtistRef[] = [];
  for (const artist of [...lead, ...tracks.flatMap((track) => track.artists ?? [])]) {
    const key = artist.id || (artist.name ? "name:" + artist.name.toLocaleLowerCase() : "");
    if (!key || seen.has(key)) continue;
    seen.add(key);
    result.push(artist);
    if (result.length >= limit) break;
  }
  return result;
}

/** Asks for the visual identity of these artists, once each (kept between sessions). */
export function requestArtistHeaders(artists: SpotifyArtistRef[]) {
  const cards = artists.flatMap(({ id }) => id && /^[A-Za-z0-9]{22}$/.test(id) ? [{ kind: "artist", id }] : []);
  if (cards.length) requestCardArt(cards);
}

/**
 * The wide header picture (Spotify's 2660 px artist header, or the picture the user chose
 * for the artist) of the first of `artists` that has one, in order. `settled` is false while
 * an artist earlier in the list has not answered yet: the page keeps waiting rather than
 * showing a later artist's picture it would then replace.
 */
export function firstArtistHeader(artists: SpotifyArtistRef[], custom?: (name: string) => string | undefined,
  known: (key: string) => CardArt | undefined = spotifyCardPictures): { url?: string; settled: boolean } {
  for (const artist of artists) {
    const own = artist.name ? custom?.(artist.name) : undefined;
    if (own) return { url: own, settled: true };
    // A Spotify artist, or a YouTube Music one (a channel).
    if (!artist.id || !/^(?:[A-Za-z0-9]{22}|UC[\w-]{22})$/.test(artist.id)) continue;
    const art = known("artist:" + artist.id);
    if (!art) return { settled: false };
    if (art.banner) return { url: art.banner, settled: true };
  }
  return { settled: true };
}
