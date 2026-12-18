// Data model of the local music library: artists, albums, compilations and discs.
// The native scanner already resolves albums the way Kodi does (MusicBrainz release id,
// album artist + title, folder + title; "Various Artists" for compilations; disc folders
// merged) and sends `albumId`, `artists` and `albumArtist`. These helpers keep older indexes
// and the browser preview working with the same rules. Pure functions, no imports at runtime.
import type { Track } from "./asterApi";

export const VARIOUS_ARTISTS = "Various Artists";
export type Album = [id: string, tracks: Track[]];

/** "A; B" credits as written by older indexes. */
export const credits = (value?: string | null) => (value ?? "").split(";").map(name => name.trim()).filter(Boolean);

/** Every artist of a track, one spelling per artist across the library. */
export const trackArtists = (track: Track) => track.artists?.length ? track.artists : credits(track.artist);

/** Same comparison as the native `artist_key`: case, accents, punctuation, "&"/"and" and "The". */
export function artistKey(name: string) {
  const words = name.normalize("NFKD").replace(/[̀-ͯ]/g, "").toLowerCase()
    .replace(/[&+]/g, " and ").split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  if (words.length > 1 && words[0] === "the") words.shift();
  if (words.length > 1 && words.at(-1) === "the") words.pop();
  return words.join(" ");
}

const various = new Set(["various artists", "various", "va", "v a", "artisti vari", "vari", "artisti diversi",
  "verschiedene interpreten", "verschiedene kunstler", "varios artistas", "artistes divers", "artistes varies",
  "разные исполнители", "сборник"]);
export const isVariousArtists = (name?: string | null) => !!name && various.has(artistKey(name));

/** Sort name like Kodi's: "The Beatles" sorts under B. */
export const artistSortName = (name: string) => name.replace(/^the\s+/i, "").trim() || name;

/** A file on this computer rather than an online image: it wins over anything found online. */
export const isLocalImage = (source?: string | null) => !!source && /^(?:[a-z]:[\\/]|\\\\|\/)/i.test(source);

export const portraitFor = (item: Track, name: string) =>
  item.artistPortraits?.[name] ?? (trackArtists(item)[0] === name ? item.artistPortrait ?? undefined : undefined);

const folderOf = (path: string) => path.replace(/[\\/][^\\/]+$/, "");
const discFolder = /^(?:cd|disc|disk)[\s._#-]*\d{1,2}(?:\W.*)?$/i;

const titleWords = (title: string) => title.normalize("NFKD").replace(/[\u0300-\u036f]/g, "").toLowerCase()
  .replace(/&/g, " and ").split(/[^\p{L}\p{N}]+/u).filter(Boolean).join(" ");
const albumTitle = (label: string) => label.replace(/\s*[([]?\s*(?:disc|disk|cd)\s*\d{1,2}(?:\s+of\s+\d+)?\s*[)\]]?\s*$/i, "");

/** Album identity for tracks from an index without `albumId`, with the scanner's rules: a
 *  compilation (flag or "Various Artists") by title, an album artist with the title, otherwise
 *  the folder (disc folders merged) and the title. */
export function albumKey(track: Track) {
  if (track.albumId) return track.albumId;
  const label = track.album?.trim();
  if (!label) return undefined;
  const title = titleWords(albumTitle(label));
  if (track.compilation || isVariousArtists(track.albumArtist)) return `aa:various artists:${title}`;
  if (track.albumArtist?.trim()) return `aa:${artistKey(track.albumArtist)}:${title}`;
  let folder = folderOf(track.path);
  if (discFolder.test(folder.split(/[\\/]/).at(-1) ?? "")) folder = folderOf(folder);
  return `${folder}:${title}`;
}

/** Albums of a library, each once. Tracks arrive grouped by the scanner (`albumId`); a
 *  compilation that still comes in pieces (an older index) is joined by its title. */
export function groupAlbums(tracks: readonly Track[], locale?: string): Album[] {
  const pathOrder = new Intl.Collator(locale, { numeric: true });
  const items = new Map<string, Track[]>();
  const compilations = new Map<string, string>();
  for (const track of tracks) {
    let key = albumKey(track);
    if (!key) continue;
    if (track.compilation || isVariousArtists(track.albumArtist)) {
      const title = `${titleWords(albumTitle(track.album ?? ""))}`;
      const known = compilations.get(title);
      if (known) key = known;
      else compilations.set(title, key);
    }
    const group = items.get(key);
    if (group) group.push(track);
    else items.set(key, [track]);
  }
  return [...items].map(([id, entries]): Album => [id, entries.sort((a, b) =>
    (a.discNumber ?? 1) - (b.discNumber ?? 1) ||
    (a.trackNumber ?? Infinity) - (b.trackNumber ?? Infinity) ||
    pathOrder.compare(a.path, b.path))]);
}

/** Tracks by title, the way a person reads a list: natural numbers ("2" before "10"), case,
 *  accents and leading punctuation ignored, in the interface language's order. */
export function sortTracksByTitle(tracks: readonly Track[], locale?: string): Track[] {
  const order = new Intl.Collator(locale, { sensitivity: "base", numeric: true, ignorePunctuation: true });
  const fallback = new Intl.Collator(locale, { numeric: true });
  return [...tracks].sort((a, b) => order.compare(a.title, b.title) || fallback.compare(a.title, b.title)
    || order.compare(a.artist, b.artist) || fallback.compare(a.path, b.path));
}

/** Artists with a representative track (one with a portrait when possible), sorted by sort name. */
export function groupArtists(tracks: readonly Track[], locale?: string): [string, Track][] {
  const representatives = new Map<string, Track>();
  for (const item of tracks) {
    for (const name of trackArtists(item)) {
      if (isVariousArtists(name)) continue;
      const known = representatives.get(name);
      if (!known || (!portraitFor(known, name) && portraitFor(item, name))) representatives.set(name, item);
    }
  }
  const order = new Intl.Collator(locale, { sensitivity: "base", numeric: true });
  return [...representatives].sort(([a], [b]) => order.compare(artistSortName(a), artistSortName(b)));
}

/** The album's artist line: album artist, "Various Artists" for compilations, else the track artist. */
export const albumArtistOf = (items: readonly Track[]) => {
  const first = items[0];
  if (!first) return "";
  if (first.compilation) return first.albumArtist || VARIOUS_ARTISTS;
  return first.albumArtist || first.artist;
};

/** Original release year of an album (the earliest year among its tracks). */
export const albumYear = (items: readonly Track[]) =>
  items.reduce<number | undefined>((year, item) => item.year && (!year || item.year < year) ? item.year : year, undefined);

/** Genres of an album, most frequent first. */
export function albumGenres(items: readonly Track[]) {
  const counts = new Map<string, [string, number]>();
  for (const genre of items.flatMap(item => item.genres ?? [])) {
    const key = genre.toLowerCase();
    const known = counts.get(key);
    counts.set(key, [known?.[0] ?? genre, (known?.[1] ?? 0) + 1]);
  }
  return [...counts.values()].sort((a, b) => b[1] - a[1]).map(([genre]) => genre);
}

/** Text a search can match for one track. */
export const trackSearchText = (track: Track) => [track.title, track.artist, ...trackArtists(track), track.album,
  track.albumArtist, track.year, track.releaseYear, ...(track.genres ?? [])];
