import { memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { api, isTauri, toSrc } from "../api";
import { checkMusicLibrary, listenMusicScan, musicLibrary, musicPlaylists, type LocalPlaylist, type MusicAlbumCover, type MusicScanProgress, type Track } from "../asterApi";
import { albumArtistOf, albumYear, credits, groupAlbums, groupArtists, isLocalImage, isVariousArtists, portraitFor, sortTracksByTitle, trackArtists, trackSearchText, type Album } from "../musicLibrary";
import { ArtistImagesDialog, artistImageKey, useArtistImages } from "../components/ArtistImages";
import { AsterIcon } from "../components/AsterIcon";
import { AsterSearchField } from "../components/AsterSearchField";
import { AsterLoader } from "../components/AsterLoader";
import { SectionRibbon } from "../components/SectionRibbon";
import { MusicLibraryFilters, stepMusicLibraryFilter, type MusicLibraryKind } from "../components/MusicLibraryFilters";
import { useHints, type Hint } from "../components/Hints";
import { HomeMediaIcon } from "../components/HomeMediaIcon";
import { Img } from "../components/Img";
import { AlbumDescription, ArtistBackdrop, ArtistDescription, ArtistHeader } from "../components/MusicArtistPage";
import { LoadingStack, SpotifyBackdrop, SpotifyHomeHero } from "../components/SpotifyArtwork";
import { MusicShelfArt, MusicShelfSection, MusicShelfTile } from "../components/MusicShelf";
import { InlineKeyboard } from "../components/InlineKeyboard";
import { MusicScanStatus } from "../components/MusicScanStatus";
import { MusicTransportIcon } from "../components/MusicTransportIcon";
import { PanelRowButton } from "../components/PanelList";
import { SetupAction } from "../components/SetupAction";
import { SetupScroll } from "../components/SetupScroll";
import { MusicHomeBackdropFrame, useMusicHomeImage, type MusicHeroItem } from "../components/MusicHomeHero";
import { ShelfRail } from "../components/ShelfRail";
import { useRowScroll } from "../rowScroll";
import { musicFolders } from "../homeMedia";
import { topActionScroll, useGridColumns, useScrollFocus } from "../hooks";
import { locale, t } from "../i18n";
import { useScreenEntry, useSettled } from "../motion";
import { Layer, useInput } from "../input";
import { openLocalMusicStage, restoreLastPlayedTrack, showStageIfWanted, startTrack as startQueued, useMusic } from "../music";

/** A track started from this page: it plays, and Now playing opens when the player asked for that. */
const startTrack: typeof startQueued = (...order) => { startQueued(...order); showStageIfWanted("local"); };
import { musicTimeLabel as timeLabel } from "../musicPlayer";
import { useAlbumArtwork } from "../nowPlaying";
import { useStore } from "../store";
import { openAsterSettings } from "../settingsRoute";
import "./music-big-picture.css";
import "./music-provider.css";

const tabs = [
  { id: "home", label: "Home" },
  { id: "search", label: "Search" },
  { id: "library", label: "Library" },
] as const;
type MusicTab = typeof tabs[number]["id"];
type Command = { id: string; label: string; detail?: string; value?: ReactNode; position?: number; icon?: ReactNode; artwork?: Track; portrait?: string | null; run: () => void };
type Group = { heading?: string; layout?: "shelf" | "grid" | "actions"; rows: Command[]; loadMore?: () => void };
type Shelf = "albums" | "artists" | "tracks";
type Direction = "l" | "r" | "u" | "d";
const NO_PLAYLISTS = ["playlists"] as const;
type CollectionOrigin = { tab: MusicTab; id: string; artist: string; album: string; playlist: string; section: MusicLibraryKind; scroll: number; limit: number };

const batch = 100;
/** Deterministic shuffle for one visit, so the Home doesn't always open on the same records. */
function seededShuffle<T>(items: readonly T[], seed: number): T[] {
  const copy = [...items];
  let state = Math.floor(seed * 2 ** 32) >>> 0;
  const random = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let value = Math.imul(state ^ (state >>> 15), 1 | state);
    value ^= value + Math.imul(value ^ (value >>> 7), 61 | value);
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
  };
  for (let index = copy.length - 1; index > 0; index--) {
    const other = Math.floor(random() * (index + 1));
    [copy[index], copy[other]] = [copy[other], copy[index]];
  }
  return copy;
}
const shelfBatch = 18;
const firstShelves = { albums: shelfBatch, artists: shelfBatch, tracks: shelfBatch };
const artistKey = (artist: string) => artist.normalize("NFKC").trim().toLowerCase();
type ArtistPortrait = { artist: string; portrait?: string; background?: string; source?: string; scanId?: string };

/** Cover or portrait: a loading wave while the picture arrives, then the picture fades in once
 *  it is decoded, so a large cover never shows as an empty frame between the two. */
function Artwork({ cover, artworkRef, portrait = false, frame = false }: { cover?: string | null; artworkRef?: RefObject<HTMLSpanElement | null>; portrait?: boolean; frame?: boolean }) {
  const holder = useRef<HTMLSpanElement | null>(null);
  const [ready, setReady] = useState<string>();
  const reveal = () => {
    const shown = cover;
    const image = holder.current?.querySelector<HTMLImageElement>("img.music-bp-art-image");
    void (image?.decode() ?? Promise.resolve()).catch(() => undefined).then(() => setReady(shown ?? undefined));
  };
  return <span ref={(node) => { holder.current = node; if (artworkRef) artworkRef.current = node; }}
    className={`music-bp-art${portrait ? " music-bp-portrait" : ""}${frame ? " cover-frame" : ""}${cover ? " is-awaiting-art" : ""}`}
    data-art-ready={(!!cover && ready === cover) || undefined} aria-hidden="true">
    <AsterIcon name={portrait ? "artist" : "music"} />
    {cover && <span className="music-bp-skeleton" />}
    {cover && <Img className="music-bp-art-image" srcs={[cover]} lazy={portrait && !frame} onLoad={reveal}
      fallback={<span className="music-bp-art-missing" />} />}
    {frame && <><span className="cover-gloss" /><span className="cover-shine" /></>}
  </span>;
}

const genericArtist = (value: string) => !value || /^(?:\d{1,3}|unknown(?: artist)?|artista sconosciuto)$/i.test(value);

function displayMusicTrack(track: Track): Track {
  const artist = track.artist?.trim() ?? "";
  const title = track.title?.trim() || track.path.split(/[\\/]/).at(-1)?.replace(/\.[^.]+$/, "") || "";
  if (!genericArtist(artist)) return { ...track, title, artist };
  const split = title.match(/^(.+?)\s+[-–—]\s+(.+)$/);
  if (split && !genericArtist(split[1].trim())) return { ...track, artist: split[1].trim(), title: split[2].trim() };
  return { ...track, artist: "", title: title.replace(/^\d{1,3}\s*[.\-_]\s+/, "") };
}

function TrackArtwork({ track, frame }: { track: Track; frame?: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const element = ref.current;
    if (!element || visible) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) setVisible(true);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [visible]);
  const { cover } = useAlbumArtwork(visible && !track.cover ? track : undefined, null);
  return <Artwork cover={frame || visible ? track.cover ?? cover : null} artworkRef={ref} frame={frame} />;
}


/** The picture of a Home tile: the album's cover (found online when the files have none) or the
    artist's portrait, in the Spotify Home's tile frame. */
const ShelfCover = memo(function ShelfCover({ track, portrait, focused }: { track?: Track; portrait?: string | null; focused?: boolean }) {
  const artist = portrait !== undefined;
  const { cover } = useAlbumArtwork(!artist && track && !track.cover ? track : undefined, null);
  if (artist) return <MusicShelfArt portrait>
    <AsterIcon name="artist" />
    {portrait && <Img srcs={[portrait]} cacheLocalCover={isLocalImage(portrait)} tilePreview keepDecoded lazy={!focused} />}
  </MusicShelfArt>;
  const source = track?.cover ?? cover;
  return <MusicShelfArt>
    <AsterIcon name="music" />
    {source && <Img className="music-bp-album-cover" srcs={[source]}
      cacheLocalCover={isLocalImage(source)} tilePreview keepDecoded lazy={!focused} />}
  </MusicShelfArt>;
});

const LocalMusicShelfTile = memo(function LocalMusicShelfTile({ id, title, detail, track, portrait, focused }: {
  id: string;
  title: string;
  detail?: string;
  track?: Track;
  portrait?: string | null;
  focused: boolean;
}) {
  return <MusicShelfTile kind={portrait !== undefined ? "artist" : "album"} focused={focused}
    data-music-row={id} data-local-music-home-tile={id} title={title} subtitle={detail}
    art={<ShelfCover track={track} portrait={portrait} focused={focused} />} />;
});

const LocalMusicShelf = memo(function LocalMusicShelf({ group, focus }: {
  group: Group;
  focus?: string;
}) {
  return <MusicShelfSection title={group.heading ?? ""} focusKey={focus} onNearEnd={group.loadMore}>
    {group.rows.map((item) => <LocalMusicShelfTile key={item.id} id={item.id} title={item.label} detail={item.detail}
      track={item.artwork} portrait={item.portrait} focused={focus === item.id} />)}
  </MusicShelfSection>;
});
const LocalHomeBackdrop = memo(MusicHomeBackdropFrame);
const LocalHomeHero = memo(SpotifyHomeHero);

function localShelfTileId(target: EventTarget | null) {
  return target instanceof Element ? target.closest<HTMLElement>("[data-local-music-home-tile]")?.dataset.localMusicHomeTile : undefined;
}

function LocalArtistDescription({ artist, tracks }: { artist: string; tracks: readonly Track[] }) {
  const identifiers = useMemo(() => new Set(tracks.filter(item => trackArtists(item).length === 1).map(({ artistMbid }) => artistMbid?.trim().toLowerCase()).filter(Boolean)), [tracks]);
  const mbid = identifiers.size === 1 ? identifiers.values().next().value : undefined;
  return <ArtistDescription artist={artist} mbid={mbid} />;
}

/** Album artist line; compilations read "Various Artists" in the interface language. */
const albumArtistLabel = (item?: Track) => item?.compilation || isVariousArtists(item?.albumArtist) ? t("Various Artists") : item?.albumArtist || item?.artist;

function CollectionHeader({ title, track, album, cover, portrait, artistTracks, children }: {
  title: string; track?: Track; album: boolean; cover?: string | null; portrait: boolean; artistTracks: readonly Track[]; children: ReactNode;
}) {
  if (!album) return <ArtistHeader title={title} hasImage={portrait}>
    <LocalArtistDescription key={title} artist={title} tracks={artistTracks} />{children}
  </ArtistHeader>;
  const detail = [albumArtistLabel(track), track?.year].filter(Boolean).join(" · ");
  return <header className="music-bp-collection music-bp-album">
    <Artwork cover={cover} />
    <div className="music-bp-collection-copy">
      <h2>{title}</h2>
      {detail && <p>{detail}</p>}
      {track && !track.compilation && (track.albumArtist || track.artist) && <AlbumDescription key={title} album={title} artist={track.albumArtist || track.artist} />}
      {children}
    </div>
  </header>;
}

/** `checking`: the saved library is on screen and its folder is being listed again behind it. */
type MusicScanSnapshot = { tracks: Track[]; loading: boolean; failed: boolean; checking?: boolean; progress?: MusicScanProgress };
const emptyScan: MusicScanSnapshot = { tracks: [], loading: false, failed: false };
// The check of a folder still running, by folder: leaving the tab and coming back joins it instead of
// asking for a second one, and receives what it finds.
const folderChecks = new Map<string, { id: string; found: Promise<Track[] | null> }>();
const warmScanMs = 30_000;
// How long the first opening of the Home waits for the hero's picture before coming in without it.
const revealLimit = 1_200;

function startMusicScan(path: string, autoImages: boolean, force: boolean) {
  let current = true;
  let snapshot: MusicScanSnapshot = { ...emptyScan, loading: true };
  const listeners = new Set<(state: MusicScanSnapshot) => void>();
  const publish = (update: Partial<MusicScanSnapshot>) => {
    snapshot = { ...snapshot, ...update };
    listeners.forEach(callback => callback(snapshot));
  };
  const scanId = crypto.randomUUID();
  let checkId: string | undefined;
  const asked = performance.now();
  const incoming = new Map<string, ArtistPortrait>();
  let disposers: Array<(() => void) | undefined> = [];
  let artistTracks: Map<string, Set<number>> | undefined;
  const changedTracks = new Set<number>();
  let portraitFrame = 0;
  // Album covers found online for albums with no local artwork (Cover Art Archive, TheAudioDB).
  const albumCovers = new Map<string, string>();
  let albumTracks: Map<string, Set<number>> | undefined;
  const applyPortrait = (item: Track) => {
    let next = item;
    for (const name of trackArtists(item)) {
      const event = incoming.get(artistKey(name));
      // Pictures beside the music (artist.jpg, fanart.jpg) win over online ones.
      const background = next.artistBackgrounds?.[name];
      if (event?.background && !isLocalImage(background) && background !== event.background) {
        next = { ...next, artistBackgrounds: { ...next.artistBackgrounds, [name]: event.background } };
      }
      const portrait = portraitFor(next, name);
      if (event?.portrait && !isLocalImage(portrait) && portrait !== event.portrait) {
        next = { ...next, artistPortraits: { ...next.artistPortraits, [name]: event.portrait },
          ...(name === trackArtists(item)[0] ? { artistPortrait: event.portrait, artistPortraitSource: event.source } : {}) };
      }
    }
    const cover = !next.cover && next.albumId ? albumCovers.get(next.albumId) : undefined;
    return cover ? { ...next, cover } : next;
  };
  const flushChanges = () => {
    if (!changedTracks.size || portraitFrame) return;
    portraitFrame = requestAnimationFrame(() => {
      portraitFrame = 0;
      const indices = [...changedTracks];
      changedTracks.clear();
      const items = snapshot.tracks;
      let next = items;
      for (const index of indices) {
        if (!items[index]) continue;
        const result = applyPortrait(items[index]);
        if (result === items[index]) continue;
        if (next === items) next = [...items];
        next[index] = result;
      }
      if (next !== items) publish({ tracks: next });
    });
  };
  const covers = isTauri ? import("@tauri-apps/api/event").then(({ listen }) =>
    listen<MusicAlbumCover>("aster:music-album-cover", ({ payload }) => {
      if (!current || typeof payload?.albumId !== "string" || typeof payload.cover !== "string" || !payload.cover) return;
      albumCovers.set(payload.albumId, payload.cover);
      albumTracks?.get(payload.albumId)?.forEach(index => changedTracks.add(index));
      flushChanges();
    })).catch(() => undefined) : Promise.resolve(undefined);
  const watch = isTauri ? import("@tauri-apps/api/event").then(({ listen }) =>
    listen<ArtistPortrait>("aster:music-portrait", ({ payload }) => {
      if (!current || (payload?.scanId && payload.scanId !== scanId && payload.scanId !== checkId) || typeof payload?.artist !== "string"
        || (!payload.portrait && !payload.background)) return;
      const key = artistKey(payload.artist);
      if (!key || (artistTracks && !artistTracks.has(key))) return;
      const previous = incoming.get(key);
      incoming.set(key, { ...previous, ...payload, portrait: payload.portrait || previous?.portrait,
        background: payload.background || previous?.background, source: payload.source ?? previous?.source });
      artistTracks?.get(key)?.forEach(index => changedTracks.add(index));
      flushChanges();
    })).catch(() => undefined) : Promise.resolve(undefined);
  const report = listenMusicScan((progress) => {
    if (current && (progress.scanId === scanId || progress.scanId === checkId)) publish({ progress });
  }).catch(() => undefined);
  const show = (items: Track[]) => {
    const displayed = items.map(displayMusicTrack);
    artistTracks = new Map();
    albumTracks = new Map();
    for (const [index, item] of displayed.entries()) {
      for (const name of trackArtists(item)) {
        const key = artistKey(name);
        if (!artistTracks.has(key)) artistTracks.set(key, new Set());
        artistTracks.get(key)!.add(index);
      }
      if (item.albumId && !item.cover) {
        if (!albumTracks.has(item.albumId)) albumTracks.set(item.albumId, new Set());
        albumTracks.get(item.albumId)!.add(index);
      }
    }
    changedTracks.clear();
    publish({ tracks: displayed.map(applyPortrait) });
  };
  // Issue #24: the saved library is shown first; only then is the folder listed again, behind it, and only
  // what changed is read. A folder that is slow or does not answer leaves on screen what was saved.
  const checkFolder = async () => {
    let check = folderChecks.get(path);
    if (!check) {
      const id = crypto.randomUUID();
      const found = checkMusicLibrary(path, id).finally(() => { if (folderChecks.get(path)?.id === id) folderChecks.delete(path); });
      folderChecks.set(path, check = { id, found });
    }
    checkId = check.id;
    const lookingForPictures = () => snapshot.progress?.phase.startsWith("portraits");
    publish({ checking: true, ...(lookingForPictures() ? {} : { progress: undefined }) });
    const began = performance.now();
    try {
      const fresh = await check.found;
      if (!current) return;
      if (fresh) show(fresh);
      void api.log("info", `music: background check answered in ${Math.round(performance.now() - began)} ms, ${fresh ? `${fresh.length} tracks now shown` : "nothing to change on screen"}`);
    } catch {
      if (current) void api.log("warn", `music: background check did not finish after ${Math.round(performance.now() - began)} ms, the saved library stays on screen`);
    } finally {
      // What may still follow is the search for the pictures of new artists, which says so itself.
      if (current) publish({ checking: false, ...(lookingForPictures() ? {} : { progress: undefined }) });
    }
  };
  void Promise.all([watch, covers, report]).then((subscriptions) => {
    if (!current) { subscriptions.forEach((dispose) => dispose?.()); return undefined; }
    disposers = subscriptions;
    // Opening the tab reads the saved library; only a retry the user asked for scans the folder again.
    // The artists' pictures come with a real reading of the folder (Aster decides that), or with a retry.
    return musicLibrary(path, force, scanId, force, force);
  }).then((items) => {
    if (!current || !items) return;
    const answered = performance.now();
    show(items);
    publish({ loading: false });
    if (!isTauri) return;
    requestAnimationFrame(() => void api.log("info", `music: first render, ${items.length} tracks, library answered in ${Math.round(answered - asked)} ms, on screen ${Math.round(performance.now() - answered)} ms later`));
    // A reading the user asked for has just listed the folder itself.
    if (!force) void checkFolder();
  }, () => { if (current) { publish({ failed: true, progress: undefined }); } })
    .finally(() => { if (current) publish({ loading: false }); });
  const dispose = () => { current = false; cancelAnimationFrame(portraitFrame); disposers.forEach((unlisten) => unlisten?.()); };
  return { path, autoImages, listeners, dispose, snapshot: () => snapshot, startedAt: Date.now() };
}

// Hold one recently visited folder, including its in-flight portrait events, across tab changes.
let warmScan: ReturnType<typeof startMusicScan> | undefined;
let releaseScan: ReturnType<typeof setTimeout> | undefined;
function forgetScan() {
  clearTimeout(releaseScan);
  warmScan?.dispose();
  warmScan = undefined;
}
window.addEventListener("aster:music-library-refreshed", forgetScan);
function subscribeMusicScan(path: string, autoImages: boolean, force: boolean, receive: (value: MusicScanSnapshot) => void) {
  clearTimeout(releaseScan);
  if (warmScan && (force || warmScan.path !== path || warmScan.autoImages !== autoImages ||
      warmScan.snapshot().failed || Date.now() - warmScan.startedAt >= warmScanMs)) forgetScan();
  const scan = warmScan ??= startMusicScan(path, autoImages, force);
  let restored = false;
  const onChange = (snapshot: MusicScanSnapshot) => {
    if (!restored && snapshot.tracks.length) {
      restored = true;
      restoreLastPlayedTrack(snapshot.tracks);
    }
    receive(snapshot);
  };
  scan.listeners.add(onChange);
  onChange(scan.snapshot());
  return () => {
    scan.listeners.delete(onChange);
    if (warmScan === scan && !scan.listeners.size) releaseScan = setTimeout(forgetScan, warmScanMs);
  };
}

// Folders whose library has been read at least once. Opening the tab rescans quietly; only the
// first reading of a folder (nothing to show yet) or a scan the user asked for shows its progress.
const scannedFoldersKey = "aster.musicScannedFolders";
function scannedFolders(): string[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(scannedFoldersKey) ?? "[]");
    return Array.isArray(saved) ? saved.filter((entry): entry is string => typeof entry === "string") : [];
  } catch { return []; }
}
function rememberScannedFolder(path: string) {
  const known = scannedFolders();
  if (known.includes(path)) return;
  try { localStorage.setItem(scannedFoldersKey, JSON.stringify([...known, path].slice(-32))); } catch {}
}

export function LocalMusicBigPicture({ active, selectedFolderId, setHomeWaiting }: {
  active: boolean;
  selectedFolderId?: string | null;
  setHomeWaiting: (waiting: boolean) => void;
}) {
  const prefs = useStore((s) => s.settings?.aster);
  const folders = musicFolders(prefs);
  const folder = folders.find((entry) => entry.id === selectedFolderId)
    ?? folders.find((entry) => entry.path === prefs?.musicFolder) ?? folders[0];
  const path = folder?.path;
  const autoImages = true;
  const language = locale();
  const hasFolders = folders.length > 0;
  const [{ tracks, loading, failed: loadError, checking = false, progress: scanProgress }, setScan] = useState<MusicScanSnapshot>(() => ({ ...emptyScan, loading: Boolean(path) }));
  const forceLookup = useRef(false);
  const readCachedArtwork = useRef(false);
  const [scanAttempt, setScanAttempt] = useState(0);
  const [scanShown, setScanShown] = useState(() => Boolean(path) && !scannedFolders().includes(path!));
  const [revealed, setRevealed] = useState(() => tracks.length > 0);
  const [tab, setTab] = useState<MusicTab>(selectedFolderId ? "library" : "home");
  const [focus, setFocus] = useState<Partial<Record<MusicTab, string>>>({});
  const [direction, setDirection] = useState<Direction>();
  const [query, setQuery] = useState("");
  const [searchTyping, setSearchTyping] = useState(false);
  const customImages = useArtistImages();
  const [editImages, setEditImages] = useState(false);
  const [artist, setArtist] = useState("");
  const [albumId, setAlbumId] = useState("");
  const [playlistId, setPlaylistId] = useState("");
  const [playlistIndex, setPlaylistIndex] = useState<{ folder: string; lists: LocalPlaylist[]; failed?: boolean }>();
  const [librarySection, setLibrarySection] = useState<MusicLibraryKind>("tracks");
  const [limit, setLimit] = useState(batch);
  const [shelfLimits, setShelfLimits] = useState(firstShelves);
  const columns = useRef(new Map<string, number>());
  const pendingFocus = useRef<string | null>(null);
  const pendingScroll = useRef<number | null>(null);
  const restoredSearchScroll = useRef(false);
  const content = useRef<HTMLDivElement>(null);
  const searchField = useRef<HTMLInputElement>(null);
  const libraryGrid = useRef<HTMLDivElement>(null);
  const collectionReturn = useRef<CollectionOrigin[]>([]);
  const lastFolder = useRef<string | undefined>(undefined);
  const tabsId = useId();
  const [homeSeed, setHomeSeed] = useState(Math.random);
  const track = useMusic((s) => s.queue[s.index]);

  useEffect(() => {
    if (!active || selectedFolderId) return;
    setTab("home");
    setArtist("");
    setAlbumId("");
    setPlaylistId("");
    collectionReturn.current = [];
    setHomeSeed(Math.random());
  }, [active, selectedFolderId]);

  useEffect(() => {
    if (lastFolder.current !== path) {
      lastFolder.current = path;
      setShelfLimits(firstShelves);
      columns.current.clear();
    }
    const cachedOnly = readCachedArtwork.current;
    readCachedArtwork.current = false;
    if (!path) { setScan(emptyScan); setScanShown(false); return; }
    const force = forceLookup.current;
    forceLookup.current = false;
    setScanShown(force || !scannedFolders().includes(path));
    return subscribeMusicScan(path, autoImages && !cachedOnly, force, setScan);
  }, [path, autoImages, scanAttempt]);
  useEffect(() => {
    if (path && tracks.length) rememberScannedFolder(path);
  }, [path, tracks.length > 0]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const refreshed = (event: Event) => {
      // Read the completed batch without immediately starting a full artwork refresh.
      readCachedArtwork.current = event instanceof CustomEvent && event.detail?.missingOnly === true;
      setScanAttempt(previous => previous + 1);
    };
    window.addEventListener("aster:music-library-refreshed", refreshed);
    return () => window.removeEventListener("aster:music-library-refreshed", refreshed);
  }, []);

  useEffect(() => {
    if (selectedFolderId) setTab("library");
  }, [selectedFolderId]);

  const artists = useMemo(() => groupArtists(tracks, language), [tracks, language]);
  const albums = useMemo(() => groupAlbums(tracks, language), [tracks, language]);
  const readPlaylists = active && tab === "library" && librarySection === "playlists" && !loading && !loadError;
  useEffect(() => {
    if (!readPlaylists || !path) return;
    let active = true;
    void musicPlaylists(path).then(
      (lists) => { if (active) setPlaylistIndex({ folder: path, lists }); },
      () => { if (active) setPlaylistIndex({ folder: path, lists: [], failed: true }); },
    );
    return () => { active = false; };
  }, [path, readPlaylists, scanAttempt]);
  const playlists = useMemo(() => {
    if (!playlistIndex || playlistIndex.folder !== path) return [];
    const indexed = new Map(tracks.map(track => [track.path, track]));
    return playlistIndex.lists.flatMap(({ id, title, paths }) => {
      const songs = paths.map(path => indexed.get(path)).filter((track): track is Track => !!track);
      return songs.length ? [{ id, title, tracks: songs }] : [];
    });
  }, [path, playlistIndex, tracks]);
  const selectedPlaylist = playlists.find(({ id }) => id === playlistId);
  const selectedAlbum = albums.find(([id]) => id === albumId)?.[1];
  const collectionName = artist || selectedAlbum?.[0]?.album || selectedPlaylist?.title || "";
  const libraryRoot = tab === "library" && !collectionName;
  const pageKey = JSON.stringify([tab, artist, albumId, playlistId, libraryRoot ? librarySection : null]);
  useScreenEntry(pageKey, content);
  const collectionType = collectionName ? artist ? "artist" : selectedPlaylist ? "playlist" : "album" : undefined;
  const collectionTracks = selectedAlbum ?? selectedPlaylist?.tracks;
  const collectionTrack = collectionTracks?.find((item) => item.cover) ?? collectionTracks?.[0];
  const collectionArtwork = useAlbumArtwork(collectionTrack, null);
  const gridColumns = useGridColumns(libraryGrid, `${tab}:${librarySection}:${collectionName}`);
  // Lists of tracks read by title; an album keeps the record's own order.
  const tracksByTitle = useMemo(() => sortTracksByTitle(tracks, language), [tracks, language]);
  const library = useMemo(() => collectionTracks ?? (artist ? tracksByTitle.filter((item) => trackArtists(item).includes(artist)) : tracksByTitle),
    [tracksByTitle, artist, collectionTracks]);
  const artistAlbums = useMemo(() => artist ? albums.filter(([, entries]) =>
    entries.some((entry) => trackArtists(entry).includes(artist) || credits(entry.albumArtist).includes(artist))) : [], [albums, artist]);
  const artistImages = artist ? customImages[artistImageKey(artist)] : undefined;
  // Andrea, 19 Dec: a portrait chosen for the artist never covers a background the artist already has;
  // backgrounds first (chosen, then found), portraits only without one.
  const artistPortrait = artist ? artistImages?.background ??
    library.find(item => item.artistBackgrounds?.[artist])?.artistBackgrounds?.[artist] ??
    artistImages?.portrait ?? library.map(item => portraitFor(item, artist)).find(Boolean) : undefined;
  const { searched, foundAlbums, foundArtists } = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase(locale());
    const matches = (...values: (string | number | null | undefined)[]) =>
      values.filter(Boolean).join(" ").toLocaleLowerCase(locale()).includes(needle);
    return {
      searched: needle ? tracks.filter((item) => matches(...trackSearchText(item))) : [],
      foundAlbums: needle ? albums.filter(([, entries]) => matches(entries[0].album, albumArtistOf(entries), albumYear(entries), ...(entries[0].genres ?? []))) : [],
      foundArtists: needle ? artists.filter(([name]) => matches(name)) : [],
    };
  }, [query, tracks, albums, artists]);
  const changeTab = (id: MusicTab) => {
    // Back on a tab, the selection it had returns (or its first item), focused and in view.
    const remembered = focus[id];
    if (id !== tab || collectionName) {
      collectionReturn.current = [];
      pendingFocus.current = remembered ?? null;
      pendingScroll.current = null;
      content.current?.scrollTo({ top: 0, behavior: "instant" });
      // Keep a remembered track of the Library loaded, however far down the list it was.
      const position = id === "library" && remembered ? tracksByTitle.findIndex(({ path }) => path === remembered) : -1;
      setLimit(position >= batch ? Math.ceil((position + 1) / batch) * batch : batch);
      setArtist("");
      setAlbumId("");
      setPlaylistId("");
      setSearchTyping(false);
    }
    setTab(id);
  };
  const cycleTab = (direction: number) => {
    const i = tabs.findIndex((item) => item.id === tab);
    changeTab(tabs[(i + direction + tabs.length) % tabs.length].id);
  };
  const changeLibraryFilter = (kind: MusicLibraryKind) => {
    if (kind === librarySection) return;
    setLibrarySection(kind);
    setLimit(batch);
    setFocus((current) => ({ ...current, library: undefined }));
    content.current?.scrollTo({ top: 0, behavior: "instant" });
  };
  const folderCommand = useMemo<Command>(() => ({
    id: "add-folder", label: t(hasFolders ? "Add music folder" : "Choose music folder"),
    icon: <HomeMediaIcon kind="music" />, run: () => openAsterSettings("music", "music-folder"),
  }), [hasFolders, language]);
  const retryScan = useMemo<Command>(() => ({ id: "retry-scan", label: t("Retry music scan"),
    run: () => { forceLookup.current = true; setScanAttempt((previous) => previous + 1); },
  }), [language]);
  const folderEmpty = !!path && !loading && !loadError && !tracks.length;
  const folderActions = useMemo<Group[]>(() => loadError ? [{ rows: [retryScan] }]
    : !path || folderEmpty ? [{ rows: [folderCommand] }] : [], [loadError, retryScan, path, folderEmpty, folderCommand]);
  const trackRowId = useCallback((item: Track, index: number) => selectedPlaylist ? `playlist-track:${index}:${item.path}` : item.path,
    [selectedPlaylist]);
  const playingPath = track?.path;
  const trackRows = useCallback((items: Track[], count: number, inCollection = false): Command[] => items.slice(0, count).map((item, index) => {
    const albumArtist = selectedAlbum?.[0]?.albumArtist || selectedAlbum?.[0]?.artist;
    const detail = inCollection && selectedAlbum ? (item.artist !== albumArtist ? item.artist : undefined)
      : (inCollection && artist ? [item.album, item.year] : [item.artist, item.album, item.year]).filter(Boolean).join(" · ");
    return {
      id: trackRowId(item, index), label: item.title, detail,
      position: inCollection ? (selectedPlaylist ? index + 1 : item.trackNumber ?? index + 1) : undefined,
      value: playingPath === item.path ? <MusicTransportIcon name="play" /> : item.durationSeconds ? timeLabel(item.durationSeconds) : undefined,
      // An album page lists its tracks by number only: the cover is already the page's own picture.
      artwork: inCollection && selectedAlbum ? undefined : item, run: () => startTrack(items, index),
    };
  }), [artist, selectedAlbum, selectedPlaylist, playingPath, trackRowId]);
  const listRows = (items: Track[]) => trackRows(items, limit);

  const playActions = (items: Track[]): Command[] => [
    { id: "play-collection", label: t("Play all"), icon: <MusicTransportIcon name="play" />,
      run: () => { useMusic.setState({ shuffle: false }); startTrack(items, 0, true, true); } },
    { id: "shuffle-collection", label: t("Shuffle play"), icon: <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round"><path d="M3 7h3c5 0 6 10 11 10h3m-3-3 3 3-3 3M3 17h3c5 0 6-10 11-10h3m-3-3 3 3-3 3" /></svg>,
      run: () => { useMusic.setState({ shuffle: true }); startTrack(items, Math.floor(Math.random() * items.length), true, true); } },
  ];
  const openCollection = useCallback((kind: "artist" | "album" | "playlist", id: string, returnId: string) => {
    collectionReturn.current.push({ tab, id: returnId, artist, album: albumId, playlist: playlistId, section: librarySection,
      scroll: content.current?.scrollTop ?? 0, limit });
    pendingFocus.current = "play-collection";
    pendingScroll.current = 0;
    setArtist(kind === "artist" ? id : "");
    setAlbumId(kind === "album" ? id : "");
    setPlaylistId(kind === "playlist" ? id : "");
    setLibrarySection(kind === "artist" ? "artists" : kind === "album" ? "albums" : "playlists");
    setLimit(batch);
    setTab("library");
    setFocus((current) => ({ ...current, library: "play-collection" }));
  }, [tab, artist, albumId, playlistId, librarySection, limit]);
  const closeCollection = () => {
    const target = collectionReturn.current.pop();
    if (!target) { setArtist(""); setAlbumId(""); setPlaylistId(""); return; }
    setTab(target.tab);
    setArtist(target.artist);
    setAlbumId(target.album);
    setPlaylistId(target.playlist);
    setLibrarySection(target.section);
    setLimit(target.limit);
    pendingFocus.current = target.id;
    pendingScroll.current = target.scroll;
    setFocus((current) => ({ ...current, [target.tab]: target.id }));
  };
  const albumRows = useCallback((limit: number, prefix: string, source: Album[]): Command[] => source.slice(0, limit).map(([id, items]) => ({
    id: `${prefix}:${id}`, label: items[0].album!, detail: albumArtistLabel(items[0]), artwork: items.find((item) => item.cover) || items[0],
    run: () => openCollection("album", id, `${prefix}:${id}`),
  })), [openCollection]);
  const artistRows = useCallback((limit: number, prefix: string, source: typeof artists): Command[] => source.slice(0, limit).map(([name, artwork]) => ({
    id: `${prefix}:${name}`, label: name, portrait: customImages[artistImageKey(name)]?.portrait ?? portraitFor(artwork, name) ?? null,
    run: () => openCollection("artist", name, `${prefix}:${name}`),
  })), [customImages, openCollection]);
  // Home shows artists and records in a random order, reshuffled at every visit.
  const homeAlbums = useMemo(() => seededShuffle(albums, homeSeed), [albums, homeSeed]);
  const homeArtists = useMemo(() => seededShuffle(artists, homeSeed + .5), [artists, homeSeed]);
  // Two decades with enough records, chosen again at every visit.
  const decadeShelves = useMemo(() => {
    const decades = new Map<number, Album[]>();
    for (const album of albums) {
      const year = albumYear(album[1]);
      if (!year || year < 1900) continue;
      const decade = Math.floor(year / 10) * 10;
      const entries = decades.get(decade);
      if (entries) entries.push(album);
      else decades.set(decade, [album]);
    }
    return seededShuffle([...decades].filter(([, list]) => list.length >= 4), homeSeed + .25).slice(0, 2)
      .map(([decade, list]) => ({ decade, albums: seededShuffle(list, homeSeed + decade) }));
  }, [albums, homeSeed]);
  const shelf = useCallback((kind: Shelf, prefix: string, layout: "shelf" | "grid" = "shelf", sourceAlbums = albums, sourceArtists = artists): Group => {
    const count = shelfLimits[kind];
    const available = kind === "albums" ? sourceAlbums : kind === "artists" ? sourceArtists : tracksByTitle;
    const total = available.length;
    return {
      heading: t(kind === "albums" ? "Albums" : kind === "artists" ? "Artists" : "Tracks"),
      layout,
      rows: kind === "albums" ? albumRows(count, prefix, sourceAlbums)
        : kind === "artists" ? artistRows(count, prefix, sourceArtists) : trackRows(tracksByTitle, count),
      loadMore: count < total ? () => setShelfLimits((current) => current[kind] !== count ? current
        : { ...current, [kind]: Math.min(total, count + shelfBatch) }) : undefined,
    };
  }, [shelfLimits, albums, artists, tracksByTitle, albumRows, artistRows, trackRows, language]);
  const playlistRows = () => playlists.map(({ id, title, tracks }) => ({
    id: `library-playlist:${id}`, label: title, artwork: tracks.find((track) => track.cover) ?? tracks[0],
    detail: t(tracks.length === 1 ? "1 track" : "{n} tracks", { n: tracks.length }),
    run: () => openCollection("playlist", id, `library-playlist:${id}`),
  }));
  const collectionArtist = selectedAlbum?.[0]?.albumArtist || selectedAlbum?.[0]?.artist;
  const canOpenArtist = collectionArtist && artists.some(([name]) => name === collectionArtist);
  const collectionActions = library.length ? playActions(library) : [];
  if (artist) collectionActions.push({ id: "artist-images", label: t("Artist images"), icon: <AsterIcon name="artist" />, run: () => setEditImages(true) });
  if (canOpenArtist && collectionArtist) collectionActions.push({
    id: "album-artist", label: t("Artist"), icon: <AsterIcon name="artist" />,
    run: () => openCollection("artist", collectionArtist, "album-artist"),
  });
  const homeGroups = useMemo<Group[]>(() => tab !== "home" ? [] : [
    ...folderActions,
    ...(albums.length ? [shelf("albums", "home-album", "shelf", homeAlbums, homeArtists)]
      : tracks.length ? [shelf("tracks", "home-track")] : []),
    ...(artists.length ? [shelf("artists", "home-artist", "shelf", homeAlbums, homeArtists)] : []),
    ...decadeShelves.map(({ decade, albums: list }) => ({ heading: t("The {decade}s", { decade: String(decade).slice(-2).padStart(2, "0") }),
      layout: "shelf" as const, rows: albumRows(shelfBatch, `home-decade-${decade}`, list) })),
  ], [tab, folderActions, albums.length, artists.length, tracks.length, shelf, homeAlbums, homeArtists, decadeShelves, albumRows, language]);
  const groups: Group[] = tab === "home" ? homeGroups : tab === "search" ? [
    { rows: [{ id: "search", label: t("Search music"), run: () => setSearchTyping(true) }] },
    ...folderActions,
    // As the library's track list: the found tracks can be played or shuffled as a whole.
    ...(searched.length ? [{ layout: "actions" as const, rows: playActions(searched) }, { heading: t("Tracks"), rows: trackRows(searched, 5) }] : []),
    ...(foundAlbums.length ? [shelf("albums", "search-album", "shelf", foundAlbums)] : []),
    ...(foundArtists.length ? [shelf("artists", "search-artist", "shelf", albums, foundArtists)] : []),
  ] : [
    ...(!path || loadError || folderEmpty ? folderActions : collectionName ? [
      ...(artistAlbums.length ? [shelf("albums", "artist-album", "shelf", artistAlbums)] : []),
      { heading: t("Tracks"), rows: trackRows(library, limit, true) },
    ] : librarySection === "playlists" ? [{ layout: "grid" as const, rows: playlistRows() }] : [
      ...(library.length ? [{ layout: "actions" as const, rows: playActions(library) }] : []),
      ...(librarySection === "tracks" ? [{ rows: listRows(library) }]
        : librarySection === "albums" && albums.length ? [shelf("albums", "library-album", "grid")]
        : librarySection === "artists" && artists.length ? [shelf("artists", "library-artist", "grid")] : []),
    ]),
  ];
  const groupNavigation = useMemo(() => groups.flatMap<{ items: Command[]; loadMore?: () => void; grid?: boolean }>(({ layout, rows, loadMore }) => {
    if (!rows.length) return [];
    if (layout === "grid") {
      const rowCount = Math.ceil(rows.length / gridColumns);
      return Array.from({ length: rowCount }, (_, row) => ({
        items: rows.slice(row * gridColumns, (row + 1) * gridColumns), grid: true,
        loadMore: row + 2 >= rowCount ? loadMore : undefined,
      }));
    }
    return layout ? [{ items: rows, loadMore }] : rows.map((item) => ({ items: [item] }));
  }), [groups, gridColumns]);
  const navigation = tab === "library" && collectionActions.length && collectionName
    ? [{ items: collectionActions }, ...groupNavigation] : groupNavigation;
  const row = Math.max(0, navigation.findIndex(({ items }) => items.some(({ id }) => id === focus[tab])));
  const rowItems = navigation[row]?.items ?? [];
  const column = Math.max(0, rowItems.findIndex(({ id }) => id === focus[tab]));
  const focused = rowItems[column];
  // Andrea, 10 Dec: the accent is the picture in focus (useFocusedTileAccent in App), not the track playing.
  const rememberFocus = (id: string) => {
    const target = navigation.find(({ items }) => items.some((item) => item.id === id));
    if (target && target.items.length > 1) {
      columns.current.set(target.items[0].id, target.items.findIndex((item) => item.id === id));
    }
    setFocus((current) => current[tab] === id ? current : { ...current, [tab]: id });
  };
  const navigateFocus = (id: string, movement?: Direction) => {
    setDirection(movement);
    rememberFocus(id);
    const target = content.current?.querySelector<HTMLElement>('[data-music-row="' + CSS.escape(id) + '"]');
    pendingFocus.current = target ? null : id;
    target?.focus({ preventScroll: true });
  };
  useLayoutEffect(() => {
    const viewport = content.current;
    if (!viewport) return;
    if (pendingScroll.current !== null) {
      viewport.scrollTo({ top: pendingScroll.current, behavior: "instant" });
      restoredSearchScroll.current = tab === "search";
      pendingScroll.current = null;
    }
    const desired = pendingFocus.current;
    if (!desired) return;
    // A remembered item that is gone (the library changed) hands the focus to the first one.
    const known = navigation.some(({ items }) => items.some(({ id }) => id === desired));
    const id = known ? desired : focused?.id;
    if (!id || id !== focused?.id) return;
    const target = viewport.querySelector<HTMLElement>('[data-music-row="' + CSS.escape(id) + '"]');
    // The search field only shows the selection: focusing it would take the keyboard's keys.
    if (target) { pendingFocus.current = null; if (!(target instanceof HTMLInputElement)) target.focus({ preventScroll: true }); }
  }, [albumId, artist, playlistId, focused?.id, tab, navigation.length]);
  const changeQuery = (text: string) => {
    setQuery(text);
    setLimit(batch);
  };
  const closeSearchKeyboard = () => setSearchTyping(false);
  const goToSearchResult = () => {
    const first = groups.find(({ heading, rows }) => heading && rows.length)?.rows[0];
    if (!first) return false;
    closeSearchKeyboard();
    navigateFocus(first.id, "d");
    return true;
  };
  const submitSearch = () => {
    closeSearchKeyboard();
    if (!goToSearchResult()) searchField.current?.focus({ preventScroll: true });
  };
  const interactive = active && !searchTyping && !editImages;
  const homeReady = tab !== "home" || revealed;
  useLayoutEffect(() => { setHomeWaiting(!homeReady); }, [homeReady, setHomeWaiting]);
  const pagedTracks = tab === "library" && (collectionName || librarySection === "tracks") ? library : [];
  useEffect(() => {
    const view = content.current;
    const gridMore = groups.find(({ layout }) => layout === "grid")?.loadMore;
    if (!view || (pagedTracks.length <= limit && !gridMore)) return;
    const expand = () => {
      if (view.scrollHeight - view.clientHeight - view.scrollTop < view.clientHeight * .6) {
        if (pagedTracks.length > limit) setLimit((current) => Math.min(current + batch, pagedTracks.length));
        gridMore?.();
      }
    };
    view.addEventListener("scroll", expand, { passive: true });
    return () => view.removeEventListener("scroll", expand);
  }, [pagedTracks.length, limit, groups]);
  useEffect(() => {
    const nearEnd = Math.max(0, limit - 5);
    if (pagedTracks.length > limit && focused && pagedTracks.slice(nearEnd, limit).some((item, i) => trackRowId(item, nearEnd + i) === focused.id)) {
      setLimit(Math.min(limit + batch, pagedTracks.length));
    }
  }, [focused?.id, limit, pagedTracks]); // eslint-disable-line react-hooks/exhaustive-deps

  const rowPage = tab === "home" || tab === "search";
  useScrollFocus(content, `${tab}:${focused?.id}`, { enabled: !rowPage, retarget: true, page: pageKey });
  // The Home and Search move between their rows exactly as the Spotify Home does.
  useRowScroll(content, `${tab}:${focused?.id}`, rowPage && interactive && !collectionName && homeReady,
    tab === "home" ? ".spotify-section button:not(:disabled)" : ".music-bp-group button:not(:disabled)", pageKey, restoredSearchScroll);

  useInput((action, repeatPress) => {
    if (libraryRoot && (action === "lt" || action === "rt")) {
      if (!repeatPress) changeLibraryFilter(stepMusicLibraryFilter(librarySection, action === "lt" ? -1 : 1, NO_PLAYLISTS));
      return;
    }
    if (!collectionName && (action === "lb" || action === "rb")) {
      if (!repeatPress) cycleTab(action === "lb" ? -1 : 1);
      return;
    }
    if (action === "y") {
      if (tab !== "search" || collectionName) {
        changeTab("search");
        pendingFocus.current = "search";
        setFocus((current) => ({ ...current, search: "search" }));
      } else navigateFocus("search");
      setSearchTyping(true);
      return;
    }
    if (action === "x" && tab === "library" && path && !collectionName && !loading) {
      if (!repeatPress) retryScan.run();
      return;
    }
    if (action === "b") return collectionName ? closeCollection() : false;
    if (action === "menu" && track) return openLocalMusicStage();
    if (!homeReady && (action === "a" || action === "left" || action === "right" || action === "up" || action === "down")) return "silent";
    if (!(["a", "left", "right", "up", "down"] as const).some((candidate) => candidate === action)) return false;
    const activeElement = content.current?.ownerDocument.activeElement;
    const nativeId = activeElement instanceof HTMLElement && content.current?.contains(activeElement) ? activeElement.dataset.musicRow : undefined;
    const nativeRow = nativeId === focus[tab] || !nativeId ? -1 : navigation.findIndex(({ items }) => items.some(({ id }) => id === nativeId));
    const currentRow = nativeRow >= 0 ? nativeRow : row;
    const currentItems = navigation[currentRow]?.items ?? rowItems;
    const currentColumn = nativeRow >= 0 ? currentItems.findIndex(({ id }) => id === nativeId) : column;
    if (action === "a") return currentItems[currentColumn]?.run();
    if (action === "left" || action === "right") {
      const next = currentItems[currentColumn + (action === "left" ? -1 : 1)];
      if (action === "right" && currentColumn >= currentItems.length - 3) navigation[currentRow]?.loadMore?.();
      return next ? navigateFocus(next.id, action === "left" ? "l" : "r") : "edge";
    }
    if (action === "up" || action === "down") {
      const target = navigation[currentRow + (action === "up" ? -1 : 1)];
      if (action === "down" && navigation[currentRow]?.grid) navigation[currentRow].loadMore?.();
      if (target?.items.length) {
        const preferred = target.grid && navigation[currentRow]?.grid ? currentColumn : columns.current.get(target.items[0].id) ?? 0;
        const next = Math.min(preferred, target.items.length - 1);
        return navigateFocus(target.items[next].id, action === "up" ? "u" : "d");
      }
      return "edge";
    }
    return false;
  }, Layer.view + 1, interactive);
  const hints: Hint[] = [
    ...(homeReady ? [["a", "Select"] as Hint] : []),
    ...(!collectionName ? [[["lb", "rb"], "Music tabs"]] as Hint[] : []),
    ...(libraryRoot ? [[["lt", "rt"], "Library filters"]] as Hint[] : []),
    ...(track ? [["menu", "Now playing"]] as Hint[] : []),
    ...(tab === "library" && path && !collectionName && !loading ? [["x", "Refresh music library"]] as Hint[] : []),
    ...(collectionName ? [["b", "Back"]] as Hint[] : []), ["y", "Search"],
  ];
  useHints(hints, Layer.view + 1, interactive);

  const currentTab = tabs.find((item) => item.id === tab)!;
  const panelId = `${tabsId}-panel`;
  const libraryStatus = path && (loadError ? t("Music folder unavailable")
    : loading ? null : folderEmpty ? t("No audio files found")
    : tab === "search" && query.trim() && !searched.length && !foundAlbums.length && !foundArtists.length ? t("No matches") : null);
  const emptyPlaylists = libraryRoot && librarySection === "playlists" && path && !loading && !loadError && !folderEmpty && !playlists.length;
  const displayCommand = (item: Command, layout?: Group["layout"], primary = false) => {
    const selected = focused?.id === item.id;
    const focusItem = () => rememberFocus(item.id);
    const props = {
      "data-music-row": item.id, onFocus: focusItem,
      onClick: () => { focusItem(); item.run(); },
    };
    const framed = layout === "shelf" || layout === "grid";
    const leading = item.portrait !== undefined ? <Artwork cover={item.portrait} portrait frame={framed} />
      : item.artwork ? <TrackArtwork track={item.artwork} frame={framed} />
      : item.icon && <span className="music-bp-command-icon" aria-hidden="true">{item.icon}</span>;
    if (primary) return <SetupAction key={item.id} compact focused={selected} className="music-bp-detail-action"
      {...props}>{leading}{item.label}</SetupAction>;
    if (!layout) return <PanelRowButton key={item.id} focused={selected} row={item}
      leading={item.position === undefined ? leading : <><span className="music-bp-track-number">{item.position}</span>{leading}</>}
      className="music-bp-command" {...props} />;
    return <button key={item.id} type="button" className={`cover music-bp-tile${selected ? " is-focused" : ""}`}
      {...props}>
      {leading}
      <span className="music-bp-command-text"><strong>{item.label}</strong>{item.detail && <small>{item.detail}</small>}</span>
    </button>;
  };
  const groupSection = ({ heading, layout, rows: groupRows, loadMore }: Group, i: number) => {
    const selection = groupRows.some(({ id }) => id === focused?.id) ? focused?.id : undefined;
    return <section key={heading ?? i} className={`music-bp-group${selection ? " is-active" : ""}`}>
          {heading && <h2>{heading}</h2>}
          {layout === "actions" ? <div className="music-bp-collection-actions" {...topActionScroll(content)}>
            {groupRows.map(item => displayCommand(item, undefined, true))}
          </div> : layout === "grid" ? <div className="music-bp-library-grid" ref={libraryGrid}>
            {groupRows.map((item) => displayCommand(item, layout))}
          </div> : layout === "shelf" ? <ShelfRail homeLayout className={loadMore ? "music-bp-shelf-rows" : "music-bp-shelf-rows is-complete"}
            focusKey={selection} align="start" onNearEnd={loadMore}>
            {groupRows.map((item) => displayCommand(item, layout))}
          </ShelfRail> : <div className="music-bp-command-rows">
            {groupRows.map((item) => displayCommand(item))}
          </div>}
        </section>;
  };
  const feature = tab === "home";
  const homeHero = feature && revealed && groups.some(({ layout, rows }) => layout === "shelf" && rows.length > 0);
  // Keep the full-size artwork and title still until the navigation settles.
  const settledHero = useSettled(focused?.id, 120);
  const heroGroup = groups.find(({ layout, rows }) => layout === "shelf" && rows.some(({ id }) => id === settledHero))
    ?? groups.find(({ layout, rows }) => layout === "shelf" && rows.length > 0);
  const heroCommand = heroGroup?.rows.find(({ id }) => id === settledHero) ?? heroGroup?.rows[0];
  // The backdrop shows the picture itself at full size (the file beside the music, the
  // embedded front cover or the online one), never the tile's rendering of it.
  // Asked for before the Home is shown too: the first opening waits for this very picture (see the reveal below).
  const heroArtwork = useAlbumArtwork(feature && heroCommand?.portrait === undefined ? heroCommand?.artwork : undefined, null);
  // An artist shows the same wide background as its page (the user's own picture, fanart.jpg
  // beside the music or the online one); the square portrait only stands in when there is none.
  const heroArtist = heroCommand?.portrait !== undefined ? heroCommand.label : undefined;
  const heroBackground = heroArtist ? customImages[artistImageKey(heroArtist)]?.background
    ?? library.find(item => item.artistBackgrounds?.[heroArtist])?.artistBackgrounds?.[heroArtist] : undefined;
  const heroSource = heroBackground ?? (heroCommand?.portrait !== undefined ? heroCommand.portrait : heroArtwork.cover);
  const heroItem = useMemo<(MusicHeroItem & { images: null }) | undefined>(() => heroCommand && ({
    key: heroCommand.id, kicker: heroGroup?.heading, title: heroCommand.label, subtitle: heroCommand.detail,
    image: heroSource ? toSrc(heroSource) : undefined, portrait: heroCommand.portrait !== undefined && !heroBackground, images: null,
  }), [heroCommand, heroGroup?.heading, heroSource, heroBackground]);
  // The first opening of the Home showed every stage in turn within half a second (loader, scan line, empty tiles,
  // a row of blank circles, the title before its picture). It now waits for the library and the hero's picture
  // and comes in once, in one fade; a slow picture is not waited for longer than revealLimit. Meanwhile the rows
  // are already laid out, unseen, so their covers and portraits load during the wait instead of after it.
  const heroImage = feature && !collectionName ? heroItem?.image : undefined;
  const preparedHero = useMusicHomeImage(heroImage);
  const heroSettled = !!heroCommand && (heroCommand.portrait !== undefined || !!heroBackground || heroArtwork.coverSettled);
  const landingKey = heroItem?.key;
  const [fallbackHero, setFallbackHero] = useState<string>();
  const [showHomeScan, setShowHomeScan] = useState(revealed);
  const usingFallback = !!fallbackHero && fallbackHero === landingKey;
  const waitingSince = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (!feature) { waitingSince.current = undefined; return; }
    if (revealed) return;
    if (loading && !tracks.length) return;
    if (!tracks.length || !landingKey || preparedHero?.image) {
      setRevealed(true);
      return;
    }
    waitingSince.current ??= performance.now();
    const showFallback = () => { setFallbackHero(landingKey); setRevealed(true); };
    if (preparedHero || !heroImage && heroSettled) { showFallback(); return; }
    const timer = window.setTimeout(showFallback, Math.max(0, revealLimit - (performance.now() - waitingSince.current)));
    return () => window.clearTimeout(timer);
  }, [revealed, feature, loading, tracks.length, landingKey, heroImage, heroSettled, preparedHero]);
  useEffect(() => {
    if (fallbackHero && (!feature || fallbackHero !== landingKey)) setFallbackHero(undefined);
  }, [fallbackHero, feature, landingKey]);
  useEffect(() => {
    if (revealed && !scanShown) setShowHomeScan(true);
  }, [revealed, scanShown]);
  // The folder listed again behind the library, and the pictures of the artists it found new.
  const checkShown = checking || !!scanProgress?.phase.startsWith("portraits");
  return <>
    {editImages && artist && <ArtistImagesDialog key={artist} artist={artist} onClose={() => setEditImages(false)} />}
    {feature && !collectionName && <LocalHomeBackdrop image={usingFallback ? undefined : preparedHero?.image}
      itemKey={landingKey} portrait={heroItem?.portrait} waiting={homeHero && !usingFallback && !!heroImage && !preparedHero} visible={homeHero} />}
    {collectionType === "artist" && <ArtistBackdrop sources={[artistPortrait]} viewport={content} />}
    {/* As Spotify's album pages: the cover blurred behind the page, softly fading into it.
        The waves run until the cover is known, then it fades in. */}
    {(collectionType === "album" || collectionType === "playlist") && <SpotifyBackdrop key={collectionName} variant="cover" viewport={content}
      candidates={collectionArtwork.cover ? [toSrc(collectionArtwork.cover)] : collectionArtwork.coverSettled ? [] : null} />}
    {/* The Home is drawn exactly as the Spotify Home: its classes, hero, rows and tiles. */}
    <main className={"aster-tab-page music-bp music-provider-browse" + (feature ? " music-provider spotify-browse" : "")} aria-label={t("Music")} data-music-page={tab} data-collection={collectionType} data-dir={direction} data-home-hero={homeHero || undefined}
      onFocus={feature ? (event) => { const id = localShelfTileId(event.target); if (id) rememberFocus(id); } : undefined}
      onClick={feature ? (event) => {
        const id = localShelfTileId(event.target);
        if (!id) return;
        rememberFocus(id);
        groups.find((group) => group.rows.some((item) => item.id === id))?.rows.find((item) => item.id === id)?.run();
      } : undefined}>
      {!collectionName && <SectionRibbon active={interactive} items={tabs.map(({ id, label }) => ({ id, label: t(label) }))} value={tab} label={t("Music tabs")}
        idPrefix={tabsId} controls={panelId} onSelect={changeTab} showAll preserveSpace={!libraryRoot} />}
      {libraryRoot && <MusicLibraryFilters value={librarySection} onSelect={changeLibraryFilter} hidden={NO_PLAYLISTS} />}
      {feature && !collectionName && <LocalHomeHero item={heroItem}
        reserveSpace={!!heroItem} visible={homeHero} />}
      <SetupScroll className={feature ? "music-provider-scroll spotify-browse-scroll music-provider-page-scroll" : "music-bp-scroll"}
        frameClassName={feature ? "is-panel-list music-provider-page-frame" : "is-panel-list music-bp-scroll-frame"} viewportRef={content} label={t(currentTab.label)}>
        <div id={panelId} role={collectionName ? "region" : "tabpanel"} aria-label={collectionName || undefined} aria-labelledby={collectionName ? undefined : `${tabsId}-${currentTab.id}`} key={tab} className={feature ? "music-bp-panel is-home" : "music-bp-panel"}>
          {tab === "search" && <AsterSearchField ref={searchField} className="aster-view-search"
            data-music-row="search" value={query} aria-label={t("Search music")} placeholder={t("Search music")}
            focused={focused?.id === "search"} onFocus={() => rememberFocus("search")}
            onChange={(event) => changeQuery(event.target.value)} submit={submitSearch} submitLabel={t("Search")} />}
          {tab === "library" && collectionName && <CollectionHeader title={collectionName} album={!!collectionTracks} track={collectionTrack}
            cover={collectionArtwork.cover} portrait={Boolean(artistPortrait)} artistTracks={library}>
            <div className="music-bp-collection-actions" {...topActionScroll(content)}>{collectionActions.map((action) => displayCommand(action, undefined, true))}</div>
          </CollectionHeader>}
          {libraryStatus && <p className="music-bp-status" role={loadError ? "alert" : "status"}>{libraryStatus}</p>}
          {emptyPlaylists && (playlistIndex?.folder === path ? <p className="music-bp-status" role="status">
            {t(playlistIndex.failed ? "Could not read local playlists" : "No local playlists")}
          </p> : <AsterLoader />)}
          {(!feature || showHomeScan) && path && (scanShown || checkShown) && !loadError && !collectionName && <MusicScanStatus progress={scanProgress} waiting={loading || checking} />}
          {feature && (revealed || tracks.length > 0) && <LoadingStack loaded placeholder={null} inert={!revealed} className={revealed ? "music-bp-home-rows" : "music-bp-home-rows is-waiting"}>{homeGroups.map((group, i) => {
            const selection = group.rows.some(({ id }) => id === focused?.id) ? focused?.id : undefined;
            return group.layout === "shelf" ? <LocalMusicShelf key={group.heading ?? i} group={group} focus={selection} /> : groupSection(group, i);
          })}</LoadingStack>}
          {!feature && groups.filter(({ rows }) => rows.some(({ id }) => id !== "search")).map(groupSection)}
        </div>
      </SetupScroll>
    </main>
    {active && tab === "search" && searchTyping && <InlineKeyboard search field={searchField} value={query}
      onChange={changeQuery} onConfirm={submitSearch} onCancel={closeSearchKeyboard} onExitUp={goToSearchResult} />}
  </>;
}
