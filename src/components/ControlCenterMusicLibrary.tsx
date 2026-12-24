import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { toSrc } from "../api";
import { artEdge, hasFailed, isDecoded, isLocalArt, loadImage, Priority, thumbSrc } from "../artLoader";
import { carriesFailure } from "../failureCodes";
import { useScrollFocus } from "../hooks";
import { musicFolders } from "../homeMedia";
import { t } from "../i18n";
import { useInput } from "../input";
import { requestLocalTrackCover } from "../nowPlaying";
import { useServiceLinks } from "../serviceLinks";
import { playlistCover, spotifyCardPictures } from "../spotifyCatalog";
import type { SpotifyLibraryKind } from "../spotifyConnect";
import { spotifyPlaybackMessage } from "../spotifyConnect";
import { toast, useStore } from "../store";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { FilterRibbon } from "./FilterRibbon";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { MusicTransportIcon } from "./MusicTransportIcon";
import { PanelRowButton } from "./PanelList";
import { SetupScroll } from "./SetupScroll";
import { kindLabels, kinds, loadMusicFolders, musicCatalog, openMusicCollection, playMusicItem, playMusicTracks, rememberedMusicCollection,
  rememberedSpotifyLibrary, rememberedYouTubeLibrary, spotifyLibrary, youtubeLibrary, type MusicItem, type MusicPage, type MusicSource } from "./controlCenterMusicCatalog";

export type MusicSourceEntry = { id: MusicSource; label: string; icon: "music" | "spotify" | "youtubeMusic" };

/** The categories each source's library offers, in the order LB/RB walk them. */
const categories: Record<MusicSource, SpotifyLibraryKind[]> = {
  local: ["tracks", "albums", "artists"],
  spotify: ["playlists", "albums", "artists", "tracks"],
  youtubeMusic: ["playlists", "albums", "artists", "tracks"],
};
/** Rows drawn at a time: more follow as the list scrolls towards its end. */
const STEP = 100;
/** The message of a list that could not be read (shown translated, with A to try again). */
const LOAD_FAILED = "Could not load music";
/** Rows whose pictures a list waits for before it is shown (what fits on screen, and a few more). */
const FIRST_ROWS = 14;
/** The longest a list waits for those pictures: the ones still missing then fade in. */
const ART_WAIT = 450;

/** A row of a list: an item of the library, or «Play all» / «Shuffle play» at the top of a list of tracks. */
type Row = MusicItem & { action?: "play" | "shuffle" };
/** An opened album, playlist or artist, and how the list it was opened from was left. */
type Frame = { item: MusicItem; back: { selection?: string; scroll: number; limit: number } };
type View = { key: string; page?: MusicPage; rows: Row[]; scroll?: number };

// ---- Pictures ready before their rows ----
/* A list is shown only once the pictures of its first rows are decoded (or after ART_WAIT), so a
   row never shows its placeholder for a picture that is already known; the lists next to the
   shown one, and the collection under the selection, are read and decoded in the background.
   Covers read from local files are kept for the session. */

const localCovers = new Map<string, string | null>();

/** The row's picture; `undefined` while a local track's cover has not been read yet. */
function artOf(item: MusicItem): string | null | undefined {
  if (item.kind === "playlist" && item.collection) {
    return playlistCover(item.art, spotifyCardPictures("playlist:" + item.collection.id)?.square, item.collection.coverById) ?? null;
  }
  if (item.art) return item.art;
  const path = item.kind !== "artist" ? item.local?.path : undefined;
  return path ? localCovers.get(path) : null;
}
/** The address the row's <Img> asks for (a tile-sized copy of local art, as Img.tsx makes it). */
const artSrc = (art: string) => isLocalArt(art) ? thumbSrc(art, artEdge.cover()) : toSrc(art);

function artReady(items: MusicItem[]) {
  return items.every((item) => {
    const art = artOf(item);
    if (art === undefined) return false;
    return !art || isDecoded(artSrc(art)) || hasFailed(artSrc(art));
  });
}

function prepareArt(items: MusicItem[], priority: Priority) {
  return Promise.all(items.map(async (item) => {
    let art = artOf(item);
    if (art === undefined && item.local) {
      art = await requestLocalTrackCover(item.local.path).catch(() => null);
      localCovers.set(item.local.path, art);
    }
    if (art) await loadImage(artSrc(art), priority);
  }));
}

const withTimeout = (work: Promise<unknown>, ms: number) => Promise.race([work, new Promise((resolve) => window.setTimeout(resolve, ms))]);

/** The rows around `index` that the screen shows first. */
const firstRows = (rows: MusicItem[], index: number) => rows.slice(Math.max(0, index - 4), Math.max(0, index - 4) + FIRST_ROWS);

/** A list of tracks starts with «Play all» and «Shuffle play». */
function withActions(items: MusicItem[], owner?: MusicItem): Row[] {
  const tracks = items.filter((item) => item.kind === "track").length;
  if (!tracks) return items;
  const base = { kind: owner?.kind ?? "playlist", title: owner?.title ?? "", subtitle: t(tracks === 1 ? "1 track" : "{n} tracks", { n: tracks }) } as const;
  return [{ ...base, id: "action:play", action: "play" }, { ...base, id: "action:shuffle", action: "shuffle" }, ...items];
}

/** Andrea, 17 Dec: while more tracks of the list are still arriving, a spinner sits left of the count; once the
 *  list is complete it fades out and the count slides into its place. */
function TrackCount({ text, loading }: { text: string; loading: boolean }) {
  const reduced = useReducedMotion();
  return <span className="cc-track-count">
    <AnimatePresence initial={false} mode="popLayout">
      {loading && <motion.span key="spin" className="cc-track-count-spin" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
        exit={{ opacity: 0 }} transition={{ duration: reduced ? .12 : .24, ease: "easeOut" }}>
        <AsterLoader decorative />
      </motion.span>}
    </AnimatePresence>
    <motion.span layout={reduced ? false : "position"} transition={{ duration: .36, ease: [.16, 1, .3, 1] }}>{text}</motion.span>
  </span>;
}

/** «Artist · Album», as the play queue writes it; collections say what they hold. */
function rowDetail(item: Row) {
  if (item.action) return item.subtitle ?? "";
  const n = item.children?.length ?? 0;
  const count = n === 1 ? t("1 track") : n > 1 ? t("{n} tracks", { n }) : null;
  if (item.kind === "track") {
    const track = item.local ?? item.spotify;
    return [item.subtitle ?? track?.artist, track?.album].filter(Boolean).join(" · ") || t("Track");
  }
  if (item.kind === "album") return [item.subtitle, count].filter(Boolean).join(" · ") || t("Album");
  if (item.kind === "artist") return count ?? t("Artist");
  return item.subtitle || t("Playlist");
}

/** The play queue's artwork tile. Known pictures come with their row; local tracks without a
    cover read theirs when they scroll into view, and it fades in. */
function RowArtwork({ item }: { item: Row }) {
  const tile = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  const [resolved, setResolved] = useState<{ path: string; cover: string | null }>();
  const known = item.action ? null : artOf(item);
  const path = known === undefined ? item.local?.path : undefined;
  useEffect(() => {
    const node = tile.current;
    if (!node || !path || visible) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) setVisible(true);
    }, { rootMargin: "96px" });
    observer.observe(node);
    return () => observer.disconnect();
  }, [path, visible]);
  useEffect(() => {
    if (!path || !visible) return;
    let active = true;
    void requestLocalTrackCover(path).then((cover) => {
      localCovers.set(path, cover);
      if (active) setResolved({ path, cover });
    }, () => {});
    return () => { active = false; };
  }, [path, visible]);
  const image = known ?? (resolved?.path === path ? resolved?.cover : null);
  return <span ref={tile} className="cc-music-art" aria-hidden="true" data-music-kind={item.action ? "action" : item.kind}>
    {item.action ? <MusicTransportIcon name={item.action === "play" ? "play" : "shuffle"} />
      : <AsterIcon name={item.kind === "artist" ? "artist" : "music"} />}
    {/* Shown once: decoded and kept (artLoader), so the next list that shows it paints it at once. */}
    {image && <Img srcs={[image]} lazy cacheLocalCover tilePreview onLoad={(src) => { void loadImage(src, Priority.preload); }} />}
  </span>;
}

/** One list (or its loading state or message). Lists replace each other with a crossfade; the
    one leaving can no longer be focused or clicked. */
function Layer({ children }: { children: ReactNode }) {
  const present = useIsPresent();
  const reduced = useReducedMotion();
  return <motion.div className="cc-music-browser-layer" inert={!present || undefined}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
    transition={{ duration: reduced ? 0 : .22, ease: [0.16, 1, 0.3, 1] }}>{children}</motion.div>;
}

/** The scroller of one list. It owns its viewport (a list leaving keeps its own while it fades)
    and hands it to the window while it is the shown one; it opens where it was left. */
function ListScroll({ viewport, scroll, label, more, hasMore, loadingMore, children }: {
  viewport: RefObject<HTMLDivElement | null>; scroll?: number; label: string;
  more: () => void; hasMore: boolean; loadingMore: boolean; children: ReactNode;
}) {
  const own = useRef<HTMLDivElement>(null);
  const tail = useRef<HTMLDivElement>(null);
  const present = useIsPresent();
  const load = useRef(more);
  load.current = more;
  useLayoutEffect(() => {
    const node = own.current;
    if (!node) return;
    if (scroll) node.scrollTo({ top: scroll, behavior: "instant" });
    viewport.current = node;
    return () => { if (viewport.current === node) viewport.current = null; };
    // Once, as the list mounts.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  // The list grows as its end comes into view.
  useEffect(() => {
    const node = tail.current;
    const root = own.current;
    if (!node || !root || !present) return;
    const observer = new IntersectionObserver(([entry]) => { if (entry.isIntersecting) load.current(); }, { root, rootMargin: "160px" });
    observer.observe(node);
    return () => observer.disconnect();
  }, [present, hasMore]);
  return <SetupScroll layoutScroll className="cc-music-queue-list" frameClassName="is-panel-list" viewportRef={own} label={label}>
    {children}
    {hasMore && <div ref={tail} className="cc-music-browser-more" aria-hidden="true">
      {loadingMore && <AsterLoader delay={200} />}
    </div>}
  </SetupScroll>;
}

/* The expanded Music widget: a window like the play queue's. Andrea, 14 Dec: its header holds only
   the library's categories (LB/RB, no frame around the chosen one) and, at the top right on their
   centre line, the sources as icon tabs; the chosen category's list is below. A opens an album, a playlist or an artist (B goes back up
   to the list it was opened from) and plays a track with the whole list it is in queued; every
   list of tracks starts with «Play all» and «Shuffle play». B at the top goes back to the
   widget and its player. */
export function ControlCenterMusicLibrary({ sources, source, selectSource, back, active, priority }: {
  sources: readonly MusicSourceEntry[];
  source: MusicSource;
  selectSource: (source: MusicSource) => void;
  back?: () => void;
  active: boolean;
  priority: number;
}) {
  const present = useIsPresent();
  const prefs = useStore((state) => state.settings?.aster);
  const spotifyLinked = useServiceLinks((state) => state.spotifyProfile || state.spotifyWeb);
  const folderKey = JSON.stringify(musicFolders(prefs).map((folder) => folder.path));
  const local = useRef<{ key: string; data: ReturnType<typeof loadMusicFolders> } | null>(null);
  const [chosen, setChosen] = useState<Record<MusicSource, SpotifyLibraryKind>>({ local: "tracks", spotify: "playlists", youtubeMusic: "playlists" });
  const [trails, setTrails] = useState<Record<MusicSource, Frame[]>>({ local: [], spotify: [], youtubeMusic: [] });
  const category = chosen[source];
  const trail = trails[source];
  const opened = trail.at(-1)?.item;
  const [view, setView] = useState<View>();
  const [revision, setRevision] = useState(0);
  const localRevision = useRef(0);
  const sameScan = () => source !== "local" || revision === localRevision.current;
  /** A level that could not be read is asked again with A. */
  const [attempt, setAttempt] = useState(0);
  const [limit, setLimit] = useState(STEP);
  const [loadingMore, setLoadingMore] = useState(false);
  const [selection, setSelection] = useState<string>();
  const [zone, setZone] = useState<"list" | "sources">("list");
  const [tab, setTab] = useState(0);
  const request = useRef(0);
  const readingAhead = useRef(false);
  const playing = useRef(false);
  /** The lists read in this visit, by level: shown again at once. */
  const pages = useRef(new Map<string, MusicPage>());
  /** Where to put the selection and the scroll when a level is shown again (B from a collection). */
  const restore = useRef<{ key: string; selection?: string; scroll: number; limit: number } | undefined>(undefined);
  const card = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement | null>(null);
  const rows = view?.rows ?? [];
  const found = rows.findIndex((item) => item.id === selection);
  const i = Math.max(0, found);
  const current = rows[i];
  const shown = Math.min(rows.length, Math.max(limit, i + 1));
  const live = active && present;
  const sourceIndex = Math.max(0, sources.findIndex(({ id }) => id === source));

  const base = source === "local" ? `local|${folderKey}|${revision}` : source === "spotify" ? `spotify|${spotifyLinked}` : source;
  const keyFor = (frames: Frame[], kind = category) => frames.length ? `${base}|open|${frames.map(({ item }) => item.id).join(">")}` : `${base}|${kind}`;
  const levelKey = keyFor(trail);

  const getLocal = () => {
    if (local.current?.key === folderKey) return local.current.data;
    const data = loadMusicFolders(JSON.parse(folderKey) as string[]);
    local.current = { key: folderKey, data };
    void data.catch(() => { if (local.current?.data === data) local.current = null; });
    return data;
  };

  /** A level's list: a category of the library, or an opened collection. */
  const loadLevel = (item: MusicItem | undefined, kind: SpotifyLibraryKind, isLive: () => boolean = () => true, progress?: (page: MusicPage) => void) =>
    item ? openMusicCollection(source, item, isLive, progress)
      : source === "spotify" && spotifyLinked ? spotifyLibrary(kind, isLive, progress)
        : source === "youtubeMusic" ? youtubeLibrary(kind, isLive, progress)
        : musicCatalog(source, "library", "", kind, undefined, getLocal);
  const knownLevel = (key: string, item: MusicItem | undefined, kind: SpotifyLibraryKind) => pages.current.get(key)
    ?? (item ? rememberedMusicCollection(source, item) : source === "spotify" && spotifyLinked ? rememberedSpotifyLibrary(kind) : source === "youtubeMusic" ? rememberedYouTubeLibrary(kind) : undefined);
  const rowsOf = (page: MusicPage, item: MusicItem | undefined): Row[] => withActions(page.items, item);

  useLayoutEffect(() => {
    const refresh = () => {
      local.current = null;
      for (const key of pages.current.keys()) if (key.startsWith("local|")) pages.current.delete(key);
      // A local trail holds the previous scan's tracks and artist portraits.
      setTrails(old => old.local.length ? { ...old, local: [] } : old);
      setRevision(++localRevision.current);
    };
    if (local.current && local.current.key !== folderKey) refresh();
    window.addEventListener("aster:music-library-refreshed", refresh);
    return () => window.removeEventListener("aster:music-library-refreshed", refresh);
  }, [folderKey]);

  // The level to show: from what is known at once (with its first pictures decoded) or once read.
  useEffect(() => {
    const version = ++request.current;
    const item = opened;
    const kind = category;
    const back = restore.current?.key === levelKey ? restore.current : undefined;
    restore.current = undefined;
    const current = () => request.current === version && sameScan();
    const known = knownLevel(levelKey, item, kind);
    // Showing a remembered page can fill the visit cache synchronously.
    const needsRead = !pages.current.has(levelKey) || known?.loading || known?.incomplete;
    let committed = false;
    let latest: MusicPage | undefined;
    const loader = known ? 0 : window.setTimeout(() => {
      if (current() && !committed) setView({ key: levelKey + "|loading", rows: [] });
    }, 140);

    const commit = (page: MusicPage) => {
      if (!current()) return;
      if (!page.message && page.items.length) pages.current.set(levelKey, page);
      if (committed) {
        setView(old => old?.key === levelKey ? { ...old, page, rows: rowsOf(page, item) } : old);
        return;
      }
      committed = true;
      window.clearTimeout(loader);
      setView({ key: levelKey, page, rows: rowsOf(page, item), scroll: back?.scroll });
      setSelection(back?.selection);
      setLimit(back?.limit ?? STEP);
      setLoadingMore(false);
    };

    let waitingForArt = false;
    const refresh = (page: MusicPage) => {
      if (!current()) return;
      // Preserve usable rows if a refresh returns empty. Never leave a finished read spinning.
      if (!page.items.length && latest?.items.length) {
        if (page.loading) return;
        latest = { ...latest, loading: false };
        commit(latest);
        pages.current.delete(levelKey);
        return;
      }
      latest = page;
      if (committed) return commit(page);
      const list = rowsOf(page, item);
      const first = firstRows(list, Math.max(0, list.findIndex(row => row.id === back?.selection)));
      if (artReady(first)) return commit(page);
      // One bounded wait per visit. A newer result may arrive before the first images decode.
      if (waitingForArt) return;
      waitingForArt = true;
      const reveal = () => { if (!committed && latest) commit(latest); };
      void withTimeout(prepareArt(first, Priority.now), ART_WAIT).then(reveal, reveal);
    };

    if (known) refresh(known);
    if (needsRead) {
      void loadLevel(item, kind, current, refresh).then(refresh, (reason) => {
        refresh({ items: [], message: carriesFailure(String(reason), "spotify.not_connected") ? "Not connected"
          : carriesFailure(String(reason), "spotify.signed_out") ? "Spotify signed you out: link it again in Settings" : LOAD_FAILED });
      });
    }
    return () => { ++request.current; window.clearTimeout(loader); };
    // The level is named by its key; loadLevel reads the rest.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [levelKey, attempt]);

  // In the background: the categories next to the shown one, and the collection under the
  // selection (after a short pause on it), read and their first pictures decoded.
  const shownKey = view?.page ? view.key : undefined;
  useEffect(() => {
    if (!shownKey || shownKey !== levelKey || opened) return;
    const list = categories[source];
    const at = list.indexOf(category);
    for (const kind of [list[at + 1], list[at - 1]]) {
      if (!kind) continue;
      const key = keyFor([], kind);
      const known = pages.current.get(key);
      if (known) { void prepareArt(firstRows(withActions(known.items), 0), Priority.preload); continue; }
      void loadLevel(undefined, kind).then((page) => {
        if (!sameScan()) return;
        // An empty list read ahead is not kept: opening the category reads it again.
        if (!pages.current.has(key) && page.items.length && !page.message) pages.current.set(key, page);
        void prepareArt(firstRows(withActions(page.items), 0), Priority.preload);
      }, () => {});
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shownKey]);
  useEffect(() => {
    if (!live || !current || current.kind === "track" || current.action || !shownKey) return;
    const frames = [...trail, { item: current, back: { scroll: 0, limit: STEP } }];
    const key = keyFor(frames);
    const timer = window.setTimeout(() => {
      const known = pages.current.get(key);
      if (known) { void prepareArt(firstRows(rowsOf(known, current), 0), Priority.preload); return; }
      // One read ahead at a time: Spotify's pages are read one after the other, and a queue of
      // pages read ahead while moving through the list would hold back the one then opened.
      if (readingAhead.current) return;
      readingAhead.current = true;
      void openMusicCollection(source, current).then((page) => {
        if (!sameScan()) return;
        if (!pages.current.has(key) && page.items.length) pages.current.set(key, page);
        void prepareArt(firstRows(rowsOf(page, current), 0), Priority.preload);
      }, () => {}).finally(() => { readingAhead.current = false; });
    }, source === "local" ? 150 : 450);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [live, current?.id, shownKey]);

  // Focus follows the selection: a row of the list, or one of the source tabs.
  useScrollFocus(viewport, `${view?.key}:${i}:${current?.id}`, { enabled: zone === "list" });
  useEffect(() => {
    if (!live || !view) return;
    if (zone === "sources") {
      card.current?.querySelectorAll<HTMLElement>("[data-music-source-tab]")[tab]?.focus({ preventScroll: true });
      return;
    }
    const row = current && viewport.current?.querySelector<HTMLElement>(`[data-music-row="${CSS.escape(current.id)}"]`);
    if (row && document.activeElement === row) return;
    if (row) row.focus({ preventScroll: true });
    else if (!card.current?.contains(document.activeElement) || document.activeElement?.closest("[inert]")) card.current?.focus({ preventScroll: true });
  }, [live, view?.key, zone, tab, current?.id]);

  async function more() {
    const page = view?.page;
    if (!view || !page) return;
    if (rows.length > shown) { setLimit(shown + STEP); return; }
    if (!page.more || loadingMore) return;
    const version = request.current;
    const key = view.key;
    setLoadingMore(true);
    try {
      const next = await page.more();
      if (version !== request.current) return;
      const ids = new Set(page.items.map((row) => row.id));
      const merged: MusicPage = { items: [...page.items, ...next.items.filter((row) => !ids.has(row.id))], more: next.more };
      pages.current.set(key, merged);
      setView((old) => old?.key === key ? { ...old, page: merged, rows: rowsOf(merged, opened) } : old);
      setLimit(shown + STEP);
    } catch { if (version === request.current) toast(t("Could not load music"), "warn"); }
    finally { if (version === request.current) setLoadingMore(false); }
  }

  function changeCategory(next: SpotifyLibraryKind) {
    if (next === category && !trail.length) return;
    setChosen((old) => ({ ...old, [source]: next }));
    setTrails((old) => ({ ...old, [source]: [] }));
    setZone("list");
  }

  function changeSource(next: MusicSource) {
    setTab(Math.max(0, sources.findIndex(({ id }) => id === next)));
    selectSource(next);
  }

  function open(item: MusicItem) {
    const frame: Frame = { item, back: { selection: current?.id, scroll: viewport.current?.scrollTop ?? 0, limit } };
    setTrails((old) => ({ ...old, [source]: [...old[source], frame] }));
    setZone("list");
  }

  /** B: up to the list the shown collection was opened from, as it was left. */
  function up() {
    const frame = trail.at(-1);
    if (!frame) return back?.();
    const parent = trail.slice(0, -1);
    restore.current = { key: keyFor(parent), ...frame.back };
    setTrails((old) => ({ ...old, [source]: parent }));
    setZone("list");
  }

  function run(work: () => Promise<void>) {
    // The receiver confirms playback asynchronously. Another Spotify choice can
    // replace a slow load without waiting for the first song to start.
    if (source === "spotify") {
      void work().catch((error) => toast(spotifyPlaybackMessage(error), "warn"));
      return;
    }
    if (source === "youtubeMusic") {
      void work().catch(() => toast(t("Could not open YouTube Music"), "warn"));
      return;
    }
    if (playing.current) return;
    playing.current = true;
    void work().catch(() => toast(t("Could not control playback"), "warn")).finally(() => { playing.current = false; });
  }

  /** A row chosen: «Play all» / «Shuffle play» play the list, a track plays with the whole list
      queued after it, a collection opens. */
  function activate(row: Row) {
    const list = rows.filter((item) => !item.action);
    if (row.action) return run(() => playMusicTracks(list, row.action === "shuffle"));
    if (row.kind === "track") return run(() => playMusicItem(row, list));
    open(row);
  }

  function focusRow(index: number) {
    const id = rows[index]?.id;
    if (!id) return;
    if (index >= shown - 8) void more();
    setSelection(id);
    setZone("list");
  }

  useInput((action) => {
    if (action === "b") return up();
    const list = categories[source];
    // L2 / R2: the source before and after, as far as the first and the last.
    if ((action === "lt" || action === "rt") && sources.length > 1) {
      const next = sources[sources.findIndex(({ id }) => id === source) + (action === "lt" ? -1 : 1)];
      if (!next) return "edge";
      return changeSource(next.id);
    }
    if (action === "lb" || action === "rb") {
      // Categories change only at the top: inside a collection, B goes back first.
      if (trail.length) return "edge";
      const next = list[list.indexOf(category) + (action === "lb" ? -1 : 1)];
      if (!next) return "edge";
      changeCategory(next);
      return;
    }
    if (zone === "sources") {
      if (action === "left" || action === "right") {
        const next = tab + (action === "left" ? -1 : 1);
        if (!sources[next]) return "edge";
        setTab(next);
        return;
      }
      if (action === "down") {
        if (!current) return "edge";
        setZone("list");
        return;
      }
      if (action === "a") return changeSource(sources[tab].id);
      if (action === "up") return "edge";
      return false;
    }
    if (action === "up" || action === "down") {
      const next = i + (action === "up" ? -1 : 1);
      if (next < 0 && sources.length > 1) { setTab(sourceIndex); setZone("sources"); return; }
      if (!rows[next]) return "edge";
      focusRow(next);
      return;
    }
    if (action === "a") return current ? activate(current) : failed ? retry() : "edge";
    if (action === "left" || action === "right") return "edge";
    return false;
  }, priority, live);

  const page = view?.page;
  // Nothing to show yet: still arriving, really empty, or not read.
  const failed = !!page && !rows.length && page.message === LOAD_FAILED;
  const arriving = !!page && !rows.length && !!page.loading;
  function retry() { setAttempt((n) => n + 1); }
  const hints: Hint[] = zone === "sources" ? [["a", "Select"], ["b", "Back"], ["home", "Close"]]
    : current ? [["a", current.action || current.kind === "track" ? "Play music" : "Open"], ["b", "Back"], ["home", "Close"]]
      : failed ? [["a", "Try again"], ["b", "Back"], ["home", "Close"]]
        : [["b", "Back"], ["home", "Close"]];
  useHints(hints, priority, live);

  const title = t("Library");
  const status = page && !rows.length ? page.message ?? (source === "local" && folderKey === "[]" ? "Choose a music folder in Settings" : "No music in this category") : null;
  return <section className="cc-music-browser" aria-label={t("Music")}>
    <div className="cc-music-queue-card cc-music-browser-card" ref={card} tabIndex={-1} data-music-source={source} data-music-depth={trail.length || undefined}>
      <header>
        {sources.length > 1 && <div className="cc-music-browser-sources" role="tablist" aria-label={t("Music sources")}>
          {sources.map(({ id, icon, label }, index) => <button key={id} type="button" role="tab" className={`cc-music-browser-source${zone === "sources" && tab === index ? " is-focused" : ""}`}
            data-music-source-tab={id} aria-selected={source === id} aria-label={t(label)} title={t(label)} tabIndex={zone === "sources" && tab === index ? 0 : -1}
            onFocus={() => { setTab(index); setZone("sources"); }} onClick={() => changeSource(id)}>
            <AsterIcon name={icon} />
          </button>)}
        </div>}
        <FilterRibbon items={categories[source].map((id) => ({ id, label: t(kindLabels[kinds[id]]) }))}
          label={t("Library")} value={category} onSelect={changeCategory} showAll
          buttons={["lb", "rb"]} appearance="text" />
      </header>
      <div className="cc-music-browser-body">
        <AnimatePresence initial={false}>
          <Layer key={view?.key ?? "start"}>
            {!page || arriving ? <AsterLoader variant="block" delay={200} label={t("Loading…")} />
              : rows.length > 0 ? <ListScroll viewport={viewport} scroll={view?.scroll} label={opened?.title ?? title} more={() => void more()}
                hasMore={rows.length > shown || !!page.more || !!page.loading} loadingMore={loadingMore || (!!page.loading && shown >= rows.length)}>
                {rows.slice(0, shown).map((item, position) => <div key={item.id + ":" + position} className="cc-music-queue-entry">
                  <PanelRowButton data-music-row={item.id} tabIndex={zone === "list" && position === i ? 0 : -1}
                    row={{ label: item.action ? t(item.action === "play" ? "Play all" : "Shuffle play") : item.title,
                      detail: item.action ? <TrackCount text={rowDetail(item)} loading={loadingMore || !!page.loading} /> : rowDetail(item) }}
                    focused={zone === "list" && position === i}
                    leading={<RowArtwork item={item} />}
                    onFocus={() => { setSelection(item.id); setZone("list"); }} onClick={() => activate(item)} />
                </div>)}
              </ListScroll>
              : <p className="cc-music-queue-status" role={failed ? "alert" : "status"}>{t(status ?? "No music in this category")}</p>}
          </Layer>
        </AnimatePresence>
      </div>
    </div>
  </section>;
}
