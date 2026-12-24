import { AnimatePresence, motion } from "motion/react";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode, type RefObject } from "react";
import { ArtistImagesDialog, useArtistImages, artistImageKey } from "../components/ArtistImages";
import { AsterIcon } from "../components/AsterIcon";
import { AlbumDescription, ArtistDescription, withoutCredits } from "../components/MusicArtistPage";
import { AsterSearchField } from "../components/AsterSearchField";
import { SectionRibbon } from "../components/SectionRibbon";
import { useHints, type Hint } from "../components/Hints";
import { Img } from "../components/Img";
import { InlineKeyboard } from "../components/InlineKeyboard";
import { MusicLibraryFilters, stepMusicLibraryFilter } from "../components/MusicLibraryFilters";
import { MusicShelfArt, MusicShelfSection, MusicShelfTile } from "../components/MusicShelf";
import { MusicTransportIcon } from "../components/MusicTransportIcon";
import { SetupAction } from "../components/SetupAction";
import { SetupScroll } from "../components/SetupScroll";
import { ShelfRail } from "../components/ShelfRail";
import { AsterListening } from "../components/AsterListening";
import { AwaitedPicture, LoadingStack, preloadImages, SpotifyBackdrop, SpotifyHomeBackdrop, SpotifyHomeHero, useLoadingSweep, type SpotifyHeroItem, type SpotifyHomePicture } from "../components/SpotifyArtwork";
import { topActionScroll } from "../hooks";
import { locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { useRowScroll } from "../rowScroll";
import { showStageIfWanted } from "../music";
import { useScreenEntry, useSettled } from "../motion";
import { spotifyService, type MusicService } from "../musicService";
import { spotifyFullImage, spotifyLargeImage, type SpotifyCatalog, type SpotifyCollection, type SpotifyLibraryKind, type SpotifyRecentTrack } from "../spotifyConnect";
import { playlistCover, cardArtRevision, firstArtistHeader, heroArtists, pageArtists, rememberPageArtists, spotifyCardPictures, spotifyHeroPictures, subscribeCardArt, PROFILE_HOME_TITLES, spotifyPageKey, withRememberedRest, type SpotifyPage } from "../spotifyCatalog";
import { toast } from "../store";
import { moveMusicFocus } from "./musicProviderFocus";
import "./music-big-picture.css";
import "./music-provider.css";

type Tab = "home" | "library" | "search";
type Filter = SpotifyLibraryKind;
type GroupKind = "album" | "artist" | "playlist";
type Group = { id: string; kind: GroupKind; title: string; artist?: string; cover?: string | null; remote: SpotifyCollection; tracks: SpotifyRecentTrack[] };
type Route = { tab: Tab; group?: Group; backdrop?: SpotifyHomePicture };
type Frame = { route: Route; focus: string; scroll: number; limit: number };
/** Track rows drawn at a time, as in the Music widget's library (ControlCenterMusicLibrary.tsx):
    more follow as the selection or the scroll comes near the end of the drawn ones. */
const TRACK_STEP = 100;
/** How many rows before the last drawn one the selection asks for the next ones. */
const TRACK_AHEAD = 8;

const tabs: { id: Tab; label: string }[] = [
  { id: "home", label: "Home" }, { id: "search", label: "Search" }, { id: "library", label: "Library" },
];

const emptyCatalog: SpotifyCatalog = { tracks: [], albums: [], artists: [], playlists: [] };
const catalogKinds = ["tracks", "albums", "artists", "playlists"] as const;
function remoteGroup(collection: SpotifyCollection): Group {
  return { ...collection, id: collection.kind + ":" + collection.id, remote: collection, tracks: [] };
}

function totalDuration(tracks: SpotifyRecentTrack[]) {
  if (!tracks.length || tracks.some(({ duration }) => duration == null || !Number.isFinite(duration))) return undefined;
  const minutes = Math.round(tracks.reduce((sum, { duration }) => sum + (duration ?? 0), 0) / 60);
  if (minutes < 1) return undefined;
  return minutes >= 60 ? t("{h} h {m} min", { h: Math.floor(minutes / 60), m: minutes % 60 }) : t("{n} min", { n: minutes });
}

/** Spotify's own greeting for the shortcuts at the top of its Home. */
function dayGreeting(hour = new Date().getHours()) {
  return hour >= 5 && hour < 12 ? "Good morning" : hour >= 12 && hour < 18 ? "Good afternoon" : "Good evening";
}
const unwantedSection = /your (top|favou?rite) artists|i tuoi artisti preferiti|tes artistes préférés|deine lieblingskünstler|tus artistas favoritos|твои любимые исполнители/i;
type HomeSection = NonNullable<SpotifyCatalog["sections"]>[number];
/** A category of a single card is not a category: Spotify shelves need at least two. */
const SHELF_MINIMUM = 2;
function distinctItems<T extends { id: string; kind: string }>(items: T[]) {
  return [...new Map(items.map((item) => [item.kind + ":" + item.id, item])).values()];
}
/** The day's shortcuts lead the Home, named like Spotify does ("Good afternoon"). */
function orderHomeSections(sections: HomeSection[]): HomeSection[] {
  const kept = sections.map((section) => ({ ...section, title: PROFILE_HOME_TITLES[section.id] ? t(PROFILE_HOME_TITLES[section.id]) : section.title, items: distinctItems(section.items) }))
    .filter((section) => section.items.length >= SHELF_MINIMUM && !unwantedSection.test(section.title));
  const shortcuts = kept.filter((section) => section.shortcuts);
  return [...shortcuts.map((section) => ({ ...section, title: t(dayGreeting()) })), ...kept.filter((section) => !section.shortcuts)];
}

const shuffleIcon = <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
  <path d="M3 7h3c5 0 6 10 11 10h3m-3-3 3 3-3 3M3 17h3c5 0 6-10 11-10h3m-3-3 3 3-3 3" /></svg>;
const listenersIcon = <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
  <path d="M4 15v-3a8 8 0 0 1 16 0v3" /><rect x="3" y="14" width="4" height="6" rx="1.5" /><rect x="17" y="14" width="4" height="6" rx="1.5" /></svg>;

function trackSections(tracks: SpotifyRecentTrack[]): { disc?: number; tracks: SpotifyRecentTrack[] }[] {
  const order = (items: SpotifyRecentTrack[]) => [...items].sort((a, b) =>
    (a.trackNumber ?? Number.MAX_SAFE_INTEGER) - (b.trackNumber ?? Number.MAX_SAFE_INTEGER));
  if (!tracks.some(({ discNumber }) => discNumber != null && discNumber > 1)) return [{ tracks: order(tracks) }];
  const discs = new Map<number | undefined, SpotifyRecentTrack[]>();
  for (const track of tracks) {
    const list = discs.get(track.discNumber) ?? [];
    list.push(track);
    discs.set(track.discNumber, list);
  }
  return [...discs].sort(([a], [b]) => (a ?? Number.MAX_SAFE_INTEGER) - (b ?? Number.MAX_SAFE_INTEGER))
    .map(([disc, tracks]) => ({ disc, tracks: order(tracks) }));
}

function trackTime(duration?: number) {
  if (duration == null || !Number.isFinite(duration) || duration <= 0) return undefined;
  const seconds = Math.floor(duration);
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}

/** A cover in a tile or a row: the 640 px picture (sharp on a 4K screen too), with the waves
    until it has loaded and the icon only when there is no picture at all. */
function coverArt(source?: string | null, artist = false, lazy = false) {
  const large = spotifyLargeImage(source);
  const icon = <AsterIcon name={artist ? "artist" : "music"} />;
  return <MusicShelfArt portrait={artist} awaiting={!!large}>
    {large ? <Img srcs={large === source ? [large] : [large, source!]} fallback={icon} lazy={lazy} keepDecoded={artist} /> : icon}
  </MusicShelfArt>;
}

function artistPictures(preferred?: string | null, ...sources: (string | null | undefined)[]) {
  return [...new Set([preferred, ...sources.flatMap((source) => [spotifyLargeImage(source), source])]
    .filter((source): source is string => !!source))];
}

function shelfCover(item: Group) {
  return item.kind === "playlist" ? playlistCover(item.cover, spotifyCardPictures(item.id)?.square, item.remote?.coverById) : item.cover;
}

const SpotifyShelfCover = memo(function SpotifyShelfCover({ source, preferred, portrait, lazy }: {
  source?: string | null; preferred?: string | null; portrait: boolean; lazy?: boolean;
}) {
  if (portrait && preferred && preferred !== source && preferred !== spotifyLargeImage(source)) {
    return <MusicShelfArt portrait>
      <AwaitedPicture allowReadyFallback candidates={artistPictures(preferred, source)} fallback={<AsterIcon name="artist" />} />
    </MusicShelfArt>;
  }
  return coverArt(source, portrait, lazy);
});

const SpotifyHomeTile = memo(function SpotifyHomeTile({ id, item, source, focused, fresh, onFocus, onHover, onOpen }: {
  id: string;
  item: Group;
  source?: string | null;
  focused: boolean;
  fresh: boolean;
  onFocus: (id: string) => void;
  onHover: (id: string) => void;
  onOpen: (id: string, item: Group) => void;
}) {
  return <MusicShelfTile data-provider-action={id} kind={item.kind} focused={focused} fresh={fresh}
    onFocus={() => onFocus(id)} onClick={() => onOpen(id, item)}
    onPointerMove={(event) => { if (event.pointerType === "mouse" && (event.movementX || event.movementY)) onHover(id); }}
    art={<SpotifyShelfCover source={source} portrait={item.kind === "artist"} />}
    title={item.title} subtitle={item.artist && item.artist !== item.title ? item.artist : undefined} />;
});

type TrackContext = { cover?: string | null; album?: boolean; owner?: string };

/** A row of a list of tracks. Memoized, with handlers that never change: moving the selection
    draws again only the row that loses it and the row that takes it. Its cover loads as the
    row comes near the screen. */
const SpotifyTrackRow = memo(function SpotifyTrackRow({ item, id, focused, number, cover, album, owner, onSelect, onPlay }: {
  item: SpotifyRecentTrack; id: string; focused: boolean; number?: number; cover?: string | null; album: boolean; owner?: string;
  onSelect: (id: string) => void; onPlay: (item: SpotifyRecentTrack) => void;
}) {
  const duration = trackTime(item.duration);
  const subtitle = [item.artist && item.artist !== owner ? item.artist : undefined, album ? undefined : item.album].filter(Boolean).join(" · ");
  return <button type="button" className={`aster-row music-provider-item is-track-result${focused ? " is-focused" : ""}`}
    data-provider-action={id} onFocus={() => onSelect(id)} onClick={() => { onSelect(id); onPlay(item); }}>
    {/* An album lists its tracks by number, as Spotify does; every other list shows covers. */}
    {album ? <span className="spotify-track-number" aria-hidden="true">{number}</span> : coverArt(item.cover || cover, false, true)}
    <strong>{item.title}</strong>
    {subtitle && <small>{subtitle}</small>}
    {duration && <span className="spotify-track-time">{duration}</span>}
  </button>;
});

/** A list of tracks: its first `shown` rows. While more are left (`hasMore`), the last drawn
    row coming near the screen asks for the next ones, so scrolling by hand grows the list too. */
function SpotifyTrackList({ label, items, prefix, queue, context, shown, hasMore, focused, viewport, onSelect, onPlay, onMore }: {
  label: string; items: SpotifyRecentTrack[]; prefix: string; queue: SpotifyRecentTrack[]; context?: TrackContext;
  shown: number; hasMore: boolean; focused: string; viewport: RefObject<HTMLDivElement | null>;
  onSelect: (id: string) => void; onPlay: (item: SpotifyRecentTrack, queue: SpotifyRecentTrack[]) => void; onMore: () => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  // A row plays with the whole list queued, not only the rows drawn so far.
  const whole = useRef(queue);
  whole.current = queue;
  const play = useCallback((item: SpotifyRecentTrack) => onPlay(item, whole.current), [onPlay]);
  useEffect(() => {
    const last = hasMore ? list.current?.lastElementChild : null;
    const root = viewport.current;
    if (!last || !root) return;
    const observer = new IntersectionObserver(([entry]) => { if (entry.isIntersecting) onMore(); }, { root, rootMargin: "160px" });
    observer.observe(last);
    return () => observer.disconnect();
  }, [hasMore, shown, onMore, viewport]);
  const album = !!context?.album;
  return <section className="music-provider-result-group spotify-section" aria-label={label}>
    <h2>{label}</h2>
    <div ref={list} className="music-provider-track-results spotify-track-list">{items.slice(0, shown).map((item) => {
      const id = prefix + ":" + item.uri;
      return <SpotifyTrackRow key={id} item={item} id={id} focused={focused === id} number={album ? item.trackNumber ?? queue.indexOf(item) + 1 : undefined}
        cover={context?.cover} album={album} owner={context?.owner} onSelect={onSelect} onPlay={play} />;
    })}</div>
  </section>;
}

/** The large cover at the top of an album, playlist or artist page. */
function headerArt(candidates: string[] | null, artist = false) {
  return <span className={"music-provider-item-art spotify-header-art" + (artist ? " spotify-portrait" : "")} aria-hidden="true">
    <AwaitedPicture candidates={candidates} allowReadyFallback={artist} fallback={<AsterIcon name={artist ? "artist" : "music"} />} />
  </span>;
}

/** The tab of a music service: Spotify's, and YouTube Music's with its own `service`. */
export function SpotifyTab({ active, setHomeWaiting, service = spotifyService }: { active: boolean; setHomeWaiting: (waiting: boolean) => void; service?: MusicService }) {
  const presence = service.usePresence(active);
  const { hasTrack, connected, checked: checkedConnection } = presence;
  const [editingArtist, setEditingArtist] = useState<string>();
  const images = useArtistImages();
  const [extraPage, setExtraPage] = useState(0);
  const [catalog, setCatalog] = useState<SpotifyPage & { key: string }>({ key: "", value: emptyCatalog, more: false, partial: false });
  const [retry, setRetry] = useState(0);
  const [focused, setFocused] = useState("play");
  const [route, setRoute] = useState<Route>({ tab: "home" });
  const [filter, setFilter] = useState<Filter>("playlists");
  const [searchDraft, setSearchDraft] = useState("");
  const [query, setQuery] = useState("");
  const [keyboard, setKeyboard] = useState(false);
  const [history, setHistory] = useState<Frame[]>([]);
  const pendingHomeFocus = useRef<Pick<Frame, "focus" | "scroll"> | undefined>(undefined);
  /** The place a page is taken back to, once its rows are there. */
  const pendingReturn = useRef<Pick<Frame, "focus" | "scroll"> | undefined>(undefined);
  const [heroId, setHeroId] = useState<string>();
  const homePicture = useRef<SpotifyHomePicture>(undefined);
  const shell = useRef<HTMLElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const searchField = useRef<HTMLInputElement>(null);
  const { tab, group } = route;
  const libraryRoot = tab === "library" && !group;
  // How many track rows the shown page draws; every other page starts from the first batch.
  const pageIdOf = (page: Route) => JSON.stringify([page.tab, page.group?.id ?? null, query, page.tab === "library" && !page.group ? filter : null]);
  const pageId = pageIdOf(route);
  const [drawn, setDrawn] = useState({ page: pageId, limit: TRACK_STEP });
  const limit = drawn.page === pageId ? drawn.limit : TRACK_STEP;
  /** The track rows of this render: how many the page has, how many are drawn, and where the selection is among them. */
  const trackRows = { total: 0, shown: 0, focus: -1 };
  const moreTracks = useRef(() => {});
  moreTracks.current = () => { if (trackRows.shown < trackRows.total) setDrawn({ page: pageId, limit: trackRows.shown + TRACK_STEP }); };
  const showMoreTracks = useCallback(() => moreTracks.current(), []);
  // The selection coming near the last drawn row brings the next ones, before it gets there.
  useEffect(() => { if (trackRows.focus >= 0 && trackRows.focus >= trackRows.shown - TRACK_AHEAD) moreTracks.current(); });
  const { canBrowse, webCatalog, webLinked } = service.useLinks();
  const signedIn = connected || canBrowse || webLinked;
  useScreenEntry(JSON.stringify([canBrowse, tab, group?.id, group?.kind, tab === "library" && !group ? filter : null]), viewport);
  const modal = !!editingArtist;
  useEffect(() => {
    // The tab stays mounted while hidden: coming back finds the page, the scroll and the
    // selection as they were left. Only the keyboard focus has to be given back.
    if (!active) return;
    const frame = requestAnimationFrame(() => {
      const available = nodes();
      const target = available.find((item) => itemId(item) === focused) ?? available[0];
      if (target && target !== searchField.current) target.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active]);
  useRowScroll(viewport, focused, active && !modal && !keyboard, "[data-provider-action]:not(:disabled)", pageId);
  useLoadingSweep(shell, active, true);
  useEffect(() => {
    if (canBrowse) return;
    setFocused("play");
    setRoute((current) => current.tab === "home" && !current.group ? current : { tab: "home" });
    setHistory((current) => current.length ? [] : current);
    setKeyboard(false);
    setSearchDraft("");
    setQuery("");
  }, [canBrowse]);

  const playChoice = useRef(0);
  const playTrack = (item: SpotifyRecentTrack, queue: SpotifyRecentTrack[], shuffle?: boolean) => {
    // Another track chosen meanwhile: this one never started, and shows nothing.
    const mine = ++playChoice.current;
    void service.play(queue, item, canBrowse, shuffle).then(() => {
      if (mine !== playChoice.current) return;
      presence.started(); showStageIfWanted(service.id);
    }, (error) => {
      if (mine === playChoice.current) toast(service.playbackMessage(error), "warn");
    });
  };
  const latestPlayTrack = useRef(playTrack);
  latestPlayTrack.current = playTrack;
  const playRow = useCallback((item: SpotifyRecentTrack, queue: SpotifyRecentTrack[]) => latestPlayTrack.current(item, queue), []);
  const nodes = () => Array.from(shell.current?.querySelectorAll<HTMLElement>("[data-provider-action]:not(:disabled)") ?? []);
  const itemId = (element: HTMLElement) => element.dataset.providerAction ?? "";
  const focusAt = (id: string, scroll?: number) => {
    pendingReturn.current = undefined;
    setFocused(id);
    window.requestAnimationFrame(() => {
      if (scroll != null && viewport.current) viewport.current.scrollTo({ top: scroll, behavior: "instant" });
      const available = nodes();
      const target = available.find((item) => itemId(item) === id) ?? available[0];
      if (target && target !== searchField.current) target.focus({ preventScroll: true });
    });
  };
  const showTab = (id: Tab) => {
    if (id === tab && !group) return;
    pendingHomeFocus.current = undefined;
    setRoute({ tab: id });
    setExtraPage(0);
    setHistory([]);
    focusAt(id === "search" ? "search" : "play", 0);
  };
  const changeLibraryFilter = (kind: Filter) => {
    if (kind === filter) return;
    setFilter(kind);
    setExtraPage(0);
    focusAt(kind === "tracks" ? "library-tracks-play" : "", 0);
  };
  const openRoute = (next: Route, nextFocus: string) => {
    setHistory([...history, { route, focus: focused, scroll: viewport.current?.scrollTop ?? 0, limit }]);
    setExtraPage(0);
    setRoute(next);
    focusAt(nextFocus, 0);
  };
  const search = () => {
    if (!canBrowse) return "silent";
    if (tab !== "search" || group) showTab("search");
    else focusAt("search");
    setKeyboard(true);
  };
  const goBack = () => {
    const previous = history.at(-1);
    if (!group || !previous) return false;
    setHistory(history.slice(0, -1));
    setRoute(previous.route);
    // As it was left: the rows drawn then are drawn again, so the scroll finds its place.
    setDrawn({ page: pageIdOf(previous.route), limit: previous.limit });
    if (previous.route.tab === "home" && !previous.route.group) {
      pendingHomeFocus.current = previous;
      setFocused(previous.focus);
    } else {
      pendingReturn.current = previous;
      setFocused(previous.focus);
    }
  };
  const submitSearch = (value: string) => {
    const next = value.trim();
    setKeyboard(false);
    const normalized = next.toLocaleLowerCase(locale());
    if (normalized === query) return;
    setSearchDraft(next);
    setExtraPage(0);
    setQuery(normalized);
    focusAt("search", 0);
  };
  useInput((action, repeat) => {
    if (action === "y") return search();
    if (action === "b") return goBack();
    if (libraryRoot && canBrowse && (action === "lt" || action === "rt")) {
      if (!repeat) changeLibraryFilter(stepMusicLibraryFilter(filter, action === "lt" ? -1 : 1));
      return;
    }
    if (!group && (action === "lb" || action === "rb")) {
      const index = tabs.findIndex(({ id }) => id === tab);
      return showTab(tabs[(index + (action === "lb" ? tabs.length - 1 : 1)) % tabs.length].id);
    }
    // Start opens the player full screen, as in the local music tab.
    if (action === "menu" && hasTrack) return service.openStage();
    if (action !== "a" && action !== "up" && action !== "down" && action !== "left" && action !== "right") return false;
    if ((action === "left" || action === "right") && focused) {
      // Shelf tiles are direct siblings. A horizontal press never needs to measure the whole catalog.
      const activeTile = shell.current?.ownerDocument.activeElement;
      // The DOM focus moves immediately, including when a second press arrives before React commits.
      const current = activeTile instanceof HTMLElement && shell.current?.contains(activeTile)
        && activeTile.matches("[data-home-shelf] .home-shelf-track > [data-provider-action]") ? activeTile
        : shell.current?.querySelector<HTMLElement>(`[data-home-shelf] .home-shelf-track > [data-provider-action="${CSS.escape(focused)}"]`);
      if (current) {
        const step = (item: Element) => action === "left" ? item.previousElementSibling : item.nextElementSibling;
        let next = step(current);
        while (next?.matches(":disabled, [hidden], [inert]")) next = step(next);
        if (!(next instanceof HTMLElement) || !next.dataset.providerAction) return "edge";
        next.focus({ preventScroll: true });
        return;
      }
    }
    const available = nodes();
    const current = available.find((item) => itemId(item) === focused) ?? available[0];
    if (!current) return "edge";
    if (action === "a") {
      if (current.getAttribute("aria-disabled") === "true") return "silent";
      if (current === searchField.current) { setKeyboard(true); return; }
      current.focus({ preventScroll: true });
      current.click();
      return;
    }
    // In a long list of saved tracks, left and right jump ten tracks, stopping at the ends.
    if ((action === "left" || action === "right") && itemId(current).startsWith("library-tracks:")) {
      // Counted on the whole list: a jump past the rows drawn so far draws them first.
      const rows = currentCatalog?.value.tracks ?? [];
      const index = rows.findIndex((item) => "library-tracks:" + item.uri === itemId(current));
      const next = rows[Math.max(0, Math.min(rows.length - 1, index + (action === "right" ? 10 : -10)))];
      if (index < 0 || !next || next === rows[index]) return "edge";
      focusAt("library-tracks:" + next.uri);
      return;
    }
    // Inside a list of tracks (one column) the row above or below is the next one: no need to
    // measure every selectable thing of a long page to find it.
    if ((action === "up" || action === "down") && current.classList.contains("is-track-result")) {
      const next = action === "up" ? current.previousElementSibling : current.nextElementSibling;
      if (next instanceof HTMLElement && next.classList.contains("is-track-result") && next.dataset.providerAction) {
        next.focus({ preventScroll: true });
        setFocused(itemId(next));
        return;
      }
    }
    return moveMusicFocus(available, current, action, searchField.current, viewport.current,
      (item) => setFocused(itemId(item)), tab !== "home" || Boolean(group));
  }, Layer.view + 1, active && !modal && !keyboard);

  const focusProps = (id: string) => ({
    "data-provider-action": id,
    onFocus: () => { setFocused(id); if (tab === "home" && !group) setHeroId(id); },
    onPointerEnter: tab === "home" && !group ? () => setHeroId(id) : undefined,
  });
  const actionProps = (id: string, run: () => void) => ({
    ...focusProps(id), onClick: () => { setFocused(id); run(); },
  });
  const control = (id: string, label: string, run: () => void, icon?: ReactNode) => <SetupAction
    key={id} compact focused={focused === id} {...actionProps(id, run)}>{icon}{label}</SetupAction>;

  const renderedCards = new Set<string>();
  // Cards already drawn for each page: what a refresh adds is the rest.
  const seenCards = useRef(new Map<string, Set<string>>());
  const groupButton = (item: Group, prefix: string, owner?: string) => {
    const id = prefix + ":" + item.id;
    renderedCards.add(id);
    // A card a background refresh brings in fades in; the cards already shown stay still.
    const seen = seenCards.current.get(catalogKey);
    const fresh = !!seen?.size && !seen.has(id);
    // The same tile as the local Music Home (MusicShelf.tsx).
    const portrait = item.kind === "artist";
    const custom = portrait ? images[artistImageKey(item.title)]?.portrait : undefined;
    const knownPortrait = portrait && !custom ? service.cardPictures(item.id)?.square : undefined;
    return <MusicShelfTile key={id} kind={item.kind} focused={focused === id} fresh={fresh}
      {...actionProps(id, () => {
        // The content key is independent of which Home shelf contains the card.
        const picture = homePicture.current;
        const backdrop = tab === "home" && !group && picture?.key === item.id ? picture : undefined;
        setHistory([...history, { route, focus: id, scroll: viewport.current?.scrollTop ?? 0, limit }]);
        setRoute({ tab, group: item, backdrop });
        focusAt("collection-play", 0);
      })}
      art={<SpotifyShelfCover source={custom ?? shelfCover(item)} preferred={knownPortrait} portrait={portrait} lazy={tab === "library"} />}
      title={item.title} subtitle={item.artist && item.artist !== item.title && item.artist !== owner ? item.artist : undefined} />;
  };
  const shelf = (label: string, contents: ReactNode[]) => contents.length >= SHELF_MINIMUM &&
    <section className="music-provider-result-group spotify-section" aria-label={t(label)}>
      <h2>{t(label)}</h2><ShelfRail homeLayout className="cinema-rail spotify-shelf" focusKey={focused}>{contents}</ShelfRail>
    </section>;
  /** «Play all» and «Shuffle play» over a list of tracks, as the local Music pages show them. */
  const playAll = (prefix: string, queue: SpotifyRecentTrack[]) => queue.length > 0 &&
    <div className="spotify-feature-actions" {...topActionScroll(viewport)}>
      {control(prefix + "-play", t("Play all"), () => playTrack(queue[0], queue, false), <MusicTransportIcon name="play" />)}
      {control(prefix + "-shuffle", t("Shuffle play"), () => {
        const first = queue[Math.floor(Math.random() * queue.length)];
        if (first) playTrack(first, queue, true);
      }, shuffleIcon)}
    </div>;
  /** A list of tracks, drawn a batch at a time. `offset` and `total` place it among the track
      rows of its page (an album's discs are one list after the other): the page draws `limit`
      rows in all, and always as far as the selected one. */
  const trackList = (label: string, items: SpotifyRecentTrack[], prefix: string, queue: SpotifyRecentTrack[], context?: TrackContext, offset = 0, total = items.length) => {
    const at = focused.startsWith(prefix + ":") ? items.findIndex((item) => prefix + ":" + item.uri === focused) : -1;
    const shown = Math.min(items.length, Math.max(limit - offset, at + 1, 0));
    trackRows.total += items.length;
    trackRows.shown += shown;
    if (at >= 0) trackRows.focus = offset + at;
    if (!shown) return false;
    // The last list drawn is the one that watches for the next rows.
    const hasMore = shown < items.length || (offset + items.length < total && limit <= offset + items.length);
    return <SpotifyTrackList label={label} items={items} prefix={prefix} queue={queue} context={context} shown={shown} hasMore={hasMore}
      focused={focused} viewport={viewport} onSelect={setFocused} onPlay={playRow} onMore={showMoreTracks} />;
  };
  /** Aster keeping time while a page arrives that was never shown before. */
  const waiting = (size = "9rem") => <AsterListening size={size} />;
  const catalogKey = JSON.stringify([tab, query, filter, group?.id, retry, extraPage, webCatalog]);
  const pageRequest = { tab, group: group && { kind: group.kind, remote: group.remote }, query, filter, extraPage, webCatalog, webLinked };
  // The page as the previous visit (or session) left it: shown at once, then refreshed.
  const remembered = canBrowse ? service.rememberedPage(spotifyPageKey(pageRequest)) : undefined;
  useEffect(() => {
    if (!active || !canBrowse || (tab === "search" && !query && !group)) return;
    let live = true;
    // A Library list shows its rows as they arrive, with the rest of the previous visit's after them.
    void service.loadPage(pageRequest, () => live, (page) => { if (live) setCatalog({ key: catalogKey, ...page }); }).then(
      (page) => { if (live) setCatalog({ key: catalogKey, ...page }); },
      () => { if (live) setCatalog({ key: catalogKey, value: emptyCatalog, more: false, partial: true }); });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, canBrowse, catalogKey]);
  useEffect(() => {
    const seen = seenCards.current.get(catalogKey) ?? new Set<string>();
    renderedCards.forEach((id) => seen.add(id));
    seenCards.current.set(catalogKey, seen);
  });
  const fetched = canBrowse && catalog.key === catalogKey ? catalog : undefined;
  // A refresh that fails keeps what the previous session showed instead of an error.
  const libraryList = libraryRoot;
  // Kept from one render to the next: a list that is still arriving is merged once per change,
  // and its rows stay the same objects while only the selection moves.
  const currentCatalog = useMemo(() => {
    const shown = fetched && !(fetched.partial && remembered) ? fetched : remembered ? { key: catalogKey, ...remembered } : fetched;
    return shown && libraryList && shown !== remembered ? { key: catalogKey, ...withRememberedRest(shown, remembered, filter) } : shown;
  }, [fetched, remembered, catalogKey, libraryList, filter]);
  // The same order and words as the local music tab; Spotify's own actions where theirs would be.
  const trackLibrary = tab === "library" && !group && filter === "tracks" && !!currentCatalog?.value.tracks.length;
  const hints: Hint[] = [["a", "Select"],
    ...(!group ? [[["lb", "rb"], "Music tabs"] as Hint] : []),
    ...(libraryRoot && canBrowse ? [[["lt", "rt"], "Library filters"] as Hint] : []),
    ...(hasTrack ? [["menu", "Now playing"] as Hint] : []),
    ...(trackLibrary ? [["dpadx", "±10", true] as Hint] : []),
    ...(group ? [["b", "Back"] as Hint] : []),
    ...(canBrowse ? [["y", "Search"] as Hint] : [])];
  useHints(hints, Layer.view + 1, active && !modal && !keyboard);
  const homePage = tab === "home" && !group;
  const homeHero = homePage && canBrowse;
  // Until the connection is known, or while the Home arrives, the Home shows its own shape.
  const homeLoading = homePage && (canBrowse ? !currentCatalog : !checkedConnection);
  useLayoutEffect(() => { setHomeWaiting(homeLoading); }, [homeLoading, setHomeWaiting]);
  // Back from an artist, an album or a playlist: the page is where it was left before it is first painted.
  useLayoutEffect(() => {
    const pending = pendingReturn.current;
    const box = viewport.current;
    if (!active || !pending || !box) return;
    if (focused !== pending.focus) { pendingReturn.current = undefined; return; }
    const target = nodes().find((item) => itemId(item) === pending.focus);
    if (!target) {
      // Gone from the page meanwhile: the first thing on it takes its place.
      if (currentCatalog && !currentCatalog.loading && !currentCatalog.incomplete) focusAt("", 0);
      return;
    }
    pendingReturn.current = undefined;
    box.scrollTo({ top: pending.scroll, behavior: "instant" });
    if (target !== searchField.current) target.focus({ preventScroll: true });
  });
  // A return without a cached Home mounts the shelves after the catalog answers.
  useEffect(() => {
    const pending = pendingHomeFocus.current;
    const box = viewport.current;
    if (!active || !homePage || !currentCatalog || !pending || !box) return;
    const available = nodes();
    const target = available.find(item => itemId(item) === pending.focus)
      ?? (!currentCatalog.partial && !currentCatalog.loading && !currentCatalog.incomplete ? available[0] : undefined);
    if (!target) return;
    pendingHomeFocus.current = undefined;
    const owner = target.ownerDocument;
    if (owner.activeElement !== owner.body && owner.activeElement !== target) return;
    const firstShelf = box.querySelector("[data-home-shelf]")?.contains(target);
    box.scrollTo({ top: firstShelf ? 0 : pending.scroll, behavior: "instant" });
    if (owner.activeElement !== target) target.focus({ preventScroll: true });
  }, [active, homePage, currentCatalog]);
  const catalogSections = currentCatalog?.value.sections;
  const homeSections = useMemo(() => orderHomeSections(catalogSections ?? []), [catalogSections]);
  const homeRows = useMemo(() => homePage ? homeSections.map((section) => ({ ...section, items: section.items.map(remoteGroup) })) : [],
    [homePage, homeSections]);
  const homeCards = useMemo(() => {
    const cards = new Map<string, { item: Group; section: string }>();
    for (const section of homeRows) for (const item of section.items) {
      cards.set(section.id + ":" + item.id, { item, section: section.title });
    }
    return cards;
  }, [homeRows]);
  // Each card's banner and sharpest picture, asked once for the whole Home.
  useSyncExternalStore(subscribeCardArt, cardArtRevision);
  const searchArtists = active && !group && tab === "search" ? currentCatalog?.value.artists : undefined;
  useEffect(() => {
    if (searchArtists?.length) service.requestCardArt(searchArtists.slice(0, 12));
  }, [searchArtists]);
  const libraryArtist = active && libraryRoot && filter === "artists"
    ? currentCatalog?.value.artists.find((artist) => `library-artists:artist:${artist.id}` === focused) : undefined;
  useEffect(() => { if (libraryArtist) service.requestCardArt([libraryArtist]); }, [libraryArtist]);
  const { homeCardList, homeCardIds, homeKeys, homeFocusKeys } = useMemo(() => {
    const homeCardList = Array.from(homeCards.values(), ({ item }) => ({ kind: item.kind, id: item.remote.id }));
    const homeKeys = [...homeCards.keys()];
    return { homeCardList, homeKeys, homeCardIds: homeCardList.map(({ kind, id }) => kind + ":" + id).join("|"), homeFocusKeys: homeKeys.join("|") };
  }, [homeCards]);
  /* Point 26: a Daily Mix keeps its id while its face changes every day, and Aster stays open for days.
     Asked only when the ids changed, its pictures were never asked again after the first time. Every
     fresh reading of the Home asks again; requestCardArt only sends the cards whose pictures expired. */
  useEffect(() => { if (homeCardList.length) service.requestCardArt(homeCardList); }, [homeCardIds, currentCatalog]); // eslint-disable-line react-hooks/exhaustive-deps
  // An artist or playlist page asks for its header picture as soon as it opens.
  const groupArtKey = active && group && (group.kind === "artist" || !route.backdrop && group.kind === "playlist")
    && group.remote.id ? group.id : "";
  useEffect(() => { if (group && groupArtKey) service.requestCardArt([{ kind: group.kind, id: group.remote.id }]); }, [groupArtKey]); // eslint-disable-line react-hooks/exhaustive-deps
  /** The picture of a card behind the Home, as Spot5 composes it: the wide banner, or the large picture. */
  const cardPictures = (item: Group) => spotifyHeroPictures({ ...item.remote, cover: item.cover },
    item.kind === "artist" ? images[artistImageKey(item.title)] : undefined, (name) => images[artistImageKey(name)]?.background, service.cardPictures);
  // Settle the presentation before replacing full-screen artwork and fitting a new title.
  // The tile's focus and horizontal scroll still follow every press.
  const settledHero = useSettled(heroId, 120);
  const heroKey = settledHero && homeCards.has(settledHero) ? settledHero : homeCards.keys().next().value;
  const heroCard = heroKey ? homeCards.get(heroKey) : undefined;
  const heroPictures = heroCard && cardPictures(heroCard.item);
  const heroItem: SpotifyHeroItem | undefined = heroCard && heroPictures && {
    key: heroCard.item.id, kicker: heroCard.section, title: heroCard.item.title,
    subtitle: [t(heroCard.item.remote.track ? "Track" : heroCard.item.kind === "artist" ? "Artist" : heroCard.item.kind === "playlist" ? "Playlist" : "Album"),
      heroCard.item.artist && heroCard.item.artist !== heroCard.item.title ? heroCard.item.artist : undefined].filter(Boolean).join(" · "),
    description: heroCard.item.remote.description, ...heroPictures,
    // The card's own cover, drawn as the local Home draws a record, whenever the header
    // picture is not known in time or does not load: the hero is never left empty.
    cover: spotifyFullImage(heroCard.item.cover),
    // As the local Home: an artist's square portrait is framed on the face; a banner is not a portrait.
    portrait: heroCard.item.kind === "artist",
  };
  // The pictures next to the selected card, and the first card of every row, load ahead of
  // the selection: moving along a row then fades straight to the next picture.
  const heroIndex = heroKey ? homeKeys.indexOf(heroKey) : -1;
  const ahead = !active || !homeHero || heroIndex < 0 ? [] : [
    heroKey,
    homeKeys[heroIndex + 1], homeKeys[heroIndex - 1],
    homeKeys[heroIndex + 2], homeKeys[heroIndex - 2],
    ...homeSections.map(section => homeKeys.find(key => key.startsWith(section.id + ":"))),
  ].flatMap(key => {
    if (!key) return [];
    const card = homeCards.get(key)!.item;
    // The header picture, and the cover that stands in for it while it is unknown.
    return [cardPictures(card).images?.[0], spotifyFullImage(card.cover)[0]];
  }).filter((url): url is string => !!url);
  const aheadKey = ahead.join("|");
  useEffect(() => { preloadImages(ahead); }, [aheadKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // The artists whose header picture the selected card (and its neighbours) may borrow are
  // asked for only when needed, once each.
  const heroArtistRefs = !homeHero || heroIndex < 0 ? [] : homeKeys.slice(Math.max(0, heroIndex - 1), heroIndex + 3)
    .flatMap((key) => { const card = homeCards.get(key)!.item; return heroArtists({ kind: card.kind, id: card.remote.id, artistId: card.remote.artistId, artist: card.artist }); });
  const heroArtistKey = heroArtistRefs.map(({ id, name }) => id ?? name).join("|");
  useEffect(() => { service.requestArtistHeaders(heroArtistRefs); }, [heroArtistKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // The selection lands on something that exists once the page has arrived or Home removes a card.
  const pageReady = !!currentCatalog || !canBrowse;
  useEffect(() => {
    if (!active || modal || keyboard || !pageReady) return;
    const frame = requestAnimationFrame(() => {
      const available = nodes();
      if (!available.length || available.some((item) => itemId(item) === focused)) return;
      const first = available[0];
      const owner = first.ownerDocument;
      if (homePage && owner.activeElement !== owner.body) return;
      setFocused(itemId(first));
      if (first !== searchField.current) first.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, modal, keyboard, pageReady, catalogKey, homePage, homeFocusKeys]);

  /** The playlist page has a single, unambiguous cover, even for an activity card. */
  const detailGroup = (base: Group, detail: SpotifyCollection | undefined, tracks: SpotifyRecentTrack[]): Group => {
    if (!detail) return { ...base, tracks };
    const remote = { ...base.remote, ...Object.fromEntries(Object.entries(detail).filter(([, value]) => value != null && value !== "")),
      cover: base.kind === "playlist" ? spotifyLargeImage(detail.cover) || shelfCover(base) : base.remote.cover || spotifyLargeImage(detail.cover), background: spotifyLargeImage(detail.background || base.remote.background) } as SpotifyCollection;
    return { ...base, title: remote.title || base.title, artist: remote.artist ?? base.artist, cover: base.kind === "playlist" ? remote.cover : base.cover || remote.cover, remote, tracks };
  };
  function collectionPage(item: Group) {
    const artist = item.kind === "artist";
    const album = item.kind === "album";
    const loaded = !!currentCatalog;
    const sections = !album ? [{ tracks: item.tracks, disc: undefined }] : trackSections(item.tracks);
    const queue = sections.flatMap(section => section.tracks);
    const firstTrack = queue[0];
    const albums = artist ? currentCatalog?.value.albums.map(remoteGroup) ?? [] : [];
    const playlists = artist ? currentCatalog?.value.playlists.map(remoteGroup) ?? [] : [];
    const count = (n: number) => t(n === 1 ? "1 track" : "{n} tracks", { n });
    const owner = item.artist && item.artist !== item.title ? item.artist : undefined;
    const meta = artist ? [] : [count(Math.max(item.tracks.length, item.remote.trackCount ?? 0)), album ? totalDuration(item.tracks) : undefined].filter(Boolean);
    const openArtist = album && item.remote.artistId ? () => openRoute({ tab, group: remoteGroup({ id: item.remote.artistId!, kind: "artist", title: owner ?? "" }) }, "collection-play") : undefined;
    const customPortrait = artist ? images[artistImageKey(item.title)]?.portrait : undefined;
    const coverSource = customPortrait ?? shelfCover(item);
    // A page opened without a cover learns it with the details: it waits for them.
    const portraits = artist ? artistPictures(customPortrait ?? service.cardPictures(item.id)?.square,
      coverSource, currentCatalog?.value.detail?.cover) : [];
    const cover = portraits.length ? portraits : coverSource ? [...new Set([spotifyLargeImage(coverSource), coverSource])] : loaded ? [] : null;
    const details = <>
      {owner && <p className="spotify-feature-owner">{owner}</p>}
      {artist && item.remote.listeners && <p className="spotify-listeners">{listenersIcon}<span>{item.remote.listeners}</span></p>}
      {artist && item.title && <ArtistDescription key={item.title} artist={item.title} />}
      {!artist && (item.remote.description ? <p className="spotify-feature-description">{withoutCredits(item.remote.description)}</p>
        : album && owner && item.title ? <AlbumDescription key={item.id} album={item.title} artist={owner} /> : null)}
      {!artist && loaded && meta.length > 0 && <p className="spotify-feature-meta">{meta.join(" · ")}</p>}
      <div className="spotify-feature-actions" {...topActionScroll(viewport)}>
        {control("collection-play", t("Play all"), () => firstTrack && playTrack(firstTrack, queue, false), <MusicTransportIcon name="play" />)}
        {control("collection-shuffle", t("Shuffle play"), () => {
          const first = queue[Math.floor(Math.random() * queue.length)];
          if (first) playTrack(first, queue, true);
        }, shuffleIcon)}
        {openArtist && control("collection-artist", t("Artist"), openArtist, <AsterIcon name="artist" />)}
      </div>
    </>;
    const tracksLabel = t(artist ? "Popular tracks" : "Tracks");
    return <>
      <header className={"music-bp-collection spotify-collection-header " + (artist ? "music-bp-artist has-portrait spotify-artist-header" : "music-bp-album")} data-group-kind={item.kind}>
        {headerArt(cover, artist)}
        <div className="music-bp-collection-copy"><h2>{item.title}</h2>{details}</div>
      </header>
      <LoadingStack loaded={loaded} placeholder={waiting("5rem")}>
        {sections.map(({ tracks, disc }, index) => <div key={disc ?? "all"} className="spotify-disc">{trackList(
          disc ? t("Disc {n}", { n: disc }) : tracksLabel, tracks, "collection-track:" + (disc ?? "all"), queue,
          { cover: album ? item.cover : undefined, album, owner: artist ? item.title : album ? owner : undefined },
          sections.slice(0, index).reduce((sum, section) => sum + section.tracks.length, 0), queue.length)}</div>)}
        {shelf("Albums", albums.map((entry) => groupButton(entry, "related", item.title)))}
        {shelf("Playlists", playlists.map((entry) => groupButton(entry, "artist-playlists", item.title)))}
      </LoadingStack>
    </>;
  }

  /* The artists a page can borrow a header picture from: an album's own artist first, then
     the artists credited on its tracks; a playlist's artists in the order of its tracks. */
  const backdropArtists = !group || group.kind === "artist" ? [] : pageArtists(
    group.kind === "album" ? [{ id: currentCatalog?.value.detail?.artistId ?? group.remote.artistId, name: currentCatalog?.value.detail?.artist ?? group.artist }] : [],
    currentCatalog?.value.tracks ?? []);
  const backdropArtistsKey = backdropArtists.map(({ id, name }) => id ?? name).join("|");
  const borrowedHeaderKey = route.backdrop ? "" : backdropArtistsKey;
  useEffect(() => { if (borrowedHeaderKey) service.requestArtistHeaders(backdropArtists); }, [borrowedHeaderKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // The Home shows the same borrowed header for this card once the page has been read.
  const readArtists = !!group && group.kind !== "artist" && !!fetched && !fetched.partial;
  useEffect(() => { if (readArtists && group) rememberPageArtists(group.kind + ":" + group.remote.id, backdropArtists); }, [readArtists, backdropArtistsKey]); // eslint-disable-line react-hooks/exhaustive-deps
  const customHeader = (name: string) => images[artistImageKey(name)]?.background;
  const header = (url?: string | null) => url && !/\/image\/ab676161/.test(url) ? url : undefined;
  const artistArt = group?.kind === "artist" ? images[artistImageKey(group.title)] : undefined;
  const artistIdentity = group?.kind === "artist" ? service.cardPictures(group.id) : undefined;
  const artistBanners = group?.kind === "artist"
    ? artistArt?.background ? [artistArt.background] : spotifyFullImage(
        header(artistIdentity?.banner) || header(group.remote.background) || header(currentCatalog?.value.detail?.background))
    : undefined;

  /** The page's backdrop. Nothing is shown until the page knows which picture is right (the
      loading waves run meanwhile), and a picture never stands in for another one.
      - Artists: their header picture across the top or, without one, the colour of their
        portrait (Spotify's colour header).
      - Playlists: their own header picture (the visual identity) or, without one, the header
        picture of the first artist of the playlist that has one; never the playlist's small
        cover stretched over the page. Without any, the colour header.
      - Albums: the header picture of the album's artist (or of an artist credited on its
        tracks); only without any, the album cover, blurred. */
  const pageBackdrop = ((): { variant: "artist" | "background" | "cover" | "color"; candidates: string[] | null; tint?: string } | undefined => {
    if (!group || route.backdrop) return undefined;
    const detail = currentCatalog?.value.detail;
    const identity = group.kind === "artist" ? artistIdentity : group.kind === "album" ? undefined : service.cardPictures(group.id);
    const cover = artistArt?.portrait ?? (shelfCover(group) || detail?.cover || identity?.square);
    // The colour is sampled from a small copy: the 640 px picture is plenty.
    const tint = cover ? spotifyLargeImage(cover) : undefined;
    if (group.kind === "artist") {
      if (artistBanners?.length) return { variant: "artist", candidates: artistBanners, tint };
      if (tint) return { variant: "color", candidates: [tint] };
    }
    // While waiting, the waves take the shape of the header picture most pages end with.
    if (!currentCatalog) return { variant: group.kind === "artist" ? "color" : "background", candidates: null };
    // An artist's portrait is never a header: stretched across the page it would only be a blurred avatar.
    if (group.kind !== "album") {
      // The header picture comes from the page or, when the page has none (always with the
      // Web API profile, which knows no header pictures), from the visual identity Spotify
      // keeps for the artist or playlist, as its own apps read it.
      const wide = header(detail?.background) || header(group.remote.background) || header(identity?.banner);
      if (wide) return { variant: "background", candidates: spotifyFullImage(wide), tint };
      // The visual identity is still on its way: the page keeps its waves until it answers.
      if (!identity) return { variant: group.kind === "artist" ? "color" : "background", candidates: null };
      if (group.kind === "artist") return { variant: "color", candidates: tint ? [tint] : [] };
    }
    // A page kept from before Aster read the artists of its tracks waits for the fresh one.
    const tracks = currentCatalog.value.tracks;
    const unreadArtists = !fetched && tracks.length > 0 && tracks.every((track) => !track.artists?.length);
    const borrowed = firstArtistHeader(backdropArtists, customHeader, service.cardPictures);
    if (!borrowed.settled || (unreadArtists && !borrowed.url)) return { variant: "background", candidates: null };
    if (borrowed.url) return { variant: "background", candidates: spotifyFullImage(borrowed.url), tint };
    if (group.kind === "playlist") return { variant: "color", candidates: tint ? [tint] : [] };
    // The cover only tints the page through a heavy blur: the 640 px picture is plenty.
    return { variant: "cover", candidates: cover ? [...new Set([spotifyLargeImage(cover), cover])] : [] };
  })();
  const fade = { duration: .4, ease: [.2, .7, .2, 1] as const };
  const focusHomeTile = useCallback((id: string) => { setFocused(id); setHeroId(id); }, []);
  const openHomeTile = useRef<(id: string, item: Group) => void>(() => {});
  useLayoutEffect(() => {
    openHomeTile.current = (id, item) => {
      const song = item.remote.track;
      if (song) {
        // A track among the cards plays, with the tracks of its shelf after it.
        const shelf = homeRows.find((section) => id.startsWith(section.id + ":"));
        setFocused(id);
        playTrack(song, shelf?.items.flatMap((entry) => entry.remote.track ?? []) ?? [song]);
        return;
      }
      const picture = homePicture.current;
      const backdrop = picture?.key === item.id ? picture : undefined;
      const previousPage = { route, focus: id, scroll: viewport.current?.scrollTop ?? 0, limit };
      setFocused(id);
      setHistory((previous) => [...previous, previousPage]);
      setRoute({ tab, group: item, backdrop });
      focusAt("collection-play", 0);
    };
  });
  const pickHomeTile = useCallback((id: string, item: Group) => openHomeTile.current(id, item), []);
  const homeBody = canBrowse
    ? currentCatalog && homeRows.map(section => <MusicShelfSection key={section.id} title={section.title} data-shortcuts={section.shortcuts} focusKey={focused.startsWith(section.id + ":") ? focused : undefined}>
      {section.items.map((item) => {
        const id = section.id + ":" + item.id;
        renderedCards.add(id);
        const seen = seenCards.current.get(catalogKey);
        return <SpotifyHomeTile key={id} id={id} item={item} focused={focused === id} fresh={!!seen?.size && !seen.has(id)}
          source={(item.kind === "artist" ? images[artistImageKey(item.title)]?.portrait : undefined) ?? shelfCover(item)}
          onFocus={focusHomeTile} onHover={setHeroId} onOpen={pickHomeTile} />;
      })}
    </MusicShelfSection>)
    : connected && service.connect ? control("connect-catalog", t(service.connect.label), () => {
      void service.connect?.run().catch(() => toast(t(service.connect?.failed ?? ""), "warn"));
    }) : <p className="music-provider-message" role="status">{t(signedIn ? "Playback control is unavailable" : "Not connected")}</p>;

  return <>
    <AnimatePresence initial={false}>
      {pageBackdrop && <motion.div key="page-backdrop" className="spotify-backdrop-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
        <SpotifyBackdrop viewport={viewport} variant={pageBackdrop.variant} candidates={pageBackdrop.candidates} tintSource={pageBackdrop.tint} />
      </motion.div>}
    </AnimatePresence>
    <SpotifyHomeBackdrop item={heroItem} visible={homeHero} currentPicture={homePicture}
      handoff={route.backdrop} artistDetail={group?.kind === "artist"} artistBanners={artistBanners} viewport={viewport} />
    <main ref={shell} className="aster-tab-page music-bp music-provider music-provider-browse spotify-browse" aria-label={service.name}
      data-music-provider={service.id} data-spotify-tab={tab}
      data-home-hero={homeHero || undefined} inert={modal}>
      {!group && checkedConnection && !signedIn && <header className="spotify-page-header">
        <h1>{service.name}</h1>
      </header>}
      {!group && <SectionRibbon active={active && !keyboard} items={tabs.map((item) => ({ ...item, label: t(item.label) }))} value={tab} label={service.name} onSelect={showTab} showAll
        preserveSpace={!libraryRoot || !canBrowse} />}
      {libraryRoot && canBrowse && <MusicLibraryFilters value={filter} onSelect={changeLibraryFilter} />}
      {homePage && <SpotifyHomeHero item={heroItem} visible={homeHero} />}
      <SetupScroll className="music-provider-scroll spotify-browse-scroll music-provider-page-scroll"
        frameClassName="is-panel-list music-provider-page-frame" viewportRef={viewport} label={service.name}>
        {homePage ? <LoadingStack loaded={!homeLoading}>{homeBody}</LoadingStack> : canBrowse && <>
          {tab === "search" && !group && <div style={{display:"contents"}} {...topActionScroll(viewport)}><AsterSearchField ref={searchField} className="aster-view-search" {...focusProps("search")} focused={focused === "search"} aria-label={t(service.searchLabel)} placeholder={t(service.searchLabel)} value={searchDraft} onChange={event => setSearchDraft(event.target.value)} submit={() => submitSearch(searchDraft)} submitLabel={t("Search")} /></div>}
          {group ? collectionPage(detailGroup(group, currentCatalog?.value.detail, currentCatalog?.value.tracks ?? [])) : (tab !== "search" || !!query) &&
            <LoadingStack key={tab + ":" + query + ":" + filter} loaded={!!currentCatalog} placeholder={waiting()}>
              {currentCatalog && (tab === "library" ? filter === "tracks" ? <>{playAll("library-tracks", currentCatalog.value.tracks)}{trackList(t("Tracks"), currentCatalog.value.tracks, "library-tracks", currentCatalog.value.tracks)}</> :
                <div className="music-provider-grid">{currentCatalog.value[filter].map(item => groupButton(remoteGroup(item), "library-" + filter))}</div> : <>
                {shelf("Artists", currentCatalog.value.artists.map(item => groupButton(remoteGroup(item), "catalog-artists")))}
                {playAll("catalog-track", currentCatalog.value.tracks)}
                {trackList(t("Tracks"), currentCatalog.value.tracks.slice(0,10), "catalog-track", currentCatalog.value.tracks)}
                {(["albums","playlists"] as const).map(kind => <div key={kind} className="spotify-disc">{shelf(kind === "albums" ? "Albums" : "Playlists", currentCatalog.value[kind].map(item => groupButton(remoteGroup(item), "catalog-" + kind)))}</div>)}
              </>)}
            </LoadingStack>}
        </>}
        {canBrowse && <>
          {currentCatalog?.partial && <div role="status">{t(service.loadError)}{control("retry", t("Retry"), () => {
            const again = () => setRetry(n => n + 1);
            if (service.retry) void service.retry().then(again, again); else again();
          })}</div>}
          {currentCatalog && !currentCatalog.partial && !group && !homeSections.length && catalogKinds.every(kind => !currentCatalog.value[kind].length) && <p>{t("No music found")}</p>}
          {currentCatalog?.more && control("more", t("Show more"), () => setExtraPage(n => n + 1))}
        </>}
      </SetupScroll>
    </main>
    {editingArtist && <ArtistImagesDialog artist={editingArtist} onClose={() => setEditingArtist(undefined)} />}
    {canBrowse && keyboard && <InlineKeyboard search field={searchField} value={searchDraft} onChange={setSearchDraft}
      onConfirm={submitSearch} onCancel={() => { setKeyboard(false); focusAt("search"); }} />}
  </>;
}
