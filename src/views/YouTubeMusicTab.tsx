import { useEffect, useRef, useState, type ReactNode } from "react";
import { ArtistImagesDialog, useArtistImages, artistImageKey } from "../components/ArtistImages";
import { AsterIcon } from "../components/AsterIcon";
import { AsterSearchField } from "../components/AsterSearchField";
import { SectionRibbon } from "../components/SectionRibbon";
import { useHints, type Hint } from "../components/Hints";
import { Img } from "../components/Img";
import { ArtistBackdrop, ArtistHeader } from "../components/MusicArtistPage";
import { InlineKeyboard } from "../components/InlineKeyboard";
import { MusicProviderPlayer } from "../components/MusicProviderPlayer";
import { MusicTransportIcon } from "../components/MusicTransportIcon";
import { SetupAction } from "../components/SetupAction";
import { SetupScroll } from "../components/SetupScroll";
import { ShelfRail } from "../components/ShelfRail";
import { topActionScroll, useScrollFocus } from "../hooks";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { openYouTubeMusicStage } from "../music";
import { useScreenEntry } from "../motion";
import { usePlayback } from "../nowPlaying";
import { openAsterSettings } from "../settingsRoute";
import { toast } from "../store";
import { youtubeLibraryPaths, youtubeMusicConsent, youtubeMusicBrowse, youtubeMusicOpen, type YouTubeMusicItem } from "../youtubeMusic";
import { moveMusicFocus } from "./musicProviderFocus";
import "./music-big-picture.css";
import { AsterLoader } from "../components/AsterLoader";
import "./music-provider.css";

const SERVICE = "YouTube Music";
const sections = [
  { id: "home", label: "Home" },
  { id: "search", label: "Search" },
  { id: "library", label: "Library" },
] as const;
type Section = (typeof sections)[number]["id"];
type LibraryFilter = YouTubeMusicItem["kind"];
type PreviousCollection = { item: YouTubeMusicItem | null; focus: string };
const EMPTY_ITEMS: YouTubeMusicItem[] = [];
const searchKinds = [["track", "Tracks"], ["album", "Albums"], ["artist", "Artists"], ["playlist", "Playlists"]] as const;
let reopenPersonalLibrary = false;

export function YouTubeMusicTab({ active }: { active: boolean }) {
  const [section, setSection] = useState<Section>(() => reopenPersonalLibrary ? "library" : "home");
  const [collection, setCollection] = useState<YouTubeMusicItem | null>(null);
  const [collectionHistory, setCollectionHistory] = useState<PreviousCollection[]>([]);
  const [libraryFilter, setLibraryFilter] = useState<LibraryFilter>("playlist");
  const [libraryAvailable, setLibraryAvailable] = useState(false);
  const [playbackRevision, setPlaybackRevision] = useState(0);
  const searchReturn = useRef<{ section: Section; collection: YouTubeMusicItem | null; history: PreviousCollection[]; focus: string } | null>(null);
  const [focused, setFocused] = useState("play");
  const [result, setResult] = useState<{ key: string; items: YouTubeMusicItem[]; error?: "consent" | "catalogue" | "sign-in" }>();
  const [attempt, setAttempt] = useState(0);
  const [searchDraft, setSearchDraft] = useState("");
  const [query, setQuery] = useState("");
  const [keyboard, setKeyboard] = useState(false);
  const [showAllTracks, setShowAllTracks] = useState(false);
  const opening = useRef(false);
  const shell = useRef<HTMLElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const personalLibrary = section === "library" && !collection;
  const source = section === "library" ? "library" : "home";
  const browsePath = collection?.path ?? (personalLibrary ? youtubeLibraryPaths[libraryFilter] : undefined);
  const browseQuery = section === "search" && !collection ? query : undefined;
  const { session, control: transport } = usePlayback("youtubeMusic", active, playbackRevision);
  const canBrowse = section !== "search" || !!query || !!collection;
  const scene = JSON.stringify([section, browsePath, browseQuery]);
  useScreenEntry(JSON.stringify([section, browsePath, showAllTracks]), viewport);
  const requestKey = JSON.stringify([scene, attempt]);
  const currentResult = result?.key === requestKey ? result : undefined;
  const pending = canBrowse && !currentResult;
  const items = currentResult?.items ?? EMPTY_ITEMS;
  const searching = section === "search" && !collection;
  const searchGroups = searching ? ([searchKinds[2], searchKinds[0], searchKinds[1], searchKinds[3]] as const).flatMap(([kind, label]) => {
    if (showAllTracks && kind !== "track") return [];
    const matches = items.filter((item) => item.kind === kind);
    return matches.length ? [{ kind, label, entries: kind === "track" && !showAllTracks ? matches.slice(0, 5) : kind === "track" ? matches.slice(0, 10) : matches,
      more: kind === "track" && !showAllTracks && matches.length > 5 }] : [];
  }) : [];
  const kinds = searchKinds.map(([kind, label]) => ({ kind, label, entries: items.filter((item) => item.kind === kind) }));
  const images = useArtistImages();
  const [editingArtist, setEditingArtist] = useState<string>();
  const error = currentResult?.error;
  const returnedFrom = useRef<string | null>(null);
  useScrollFocus(viewport, `${scene}:${focused}`, { enabled: active && !keyboard });

  useEffect(() => {
    if (!active) return;
    if (reopenPersonalLibrary) { reopenPersonalLibrary = false; return; }
    setSection("home");
    setCollection(null);
    setCollectionHistory([]);
    setFocused("play");
    const frame = requestAnimationFrame(() => shell.current?.querySelector<HTMLElement>('[data-music-control="play"]')?.focus({ preventScroll: true }));
    return () => cancelAnimationFrame(frame);
  }, [active]);

  useEffect(() => {
    if (!active || !canBrowse) return;
    let live = true;
    void youtubeMusicBrowse(source, browseQuery, browsePath).then((next) => {
      if (!live) return;
      if (personalLibrary) setLibraryAvailable(true);
      setResult({ key: requestKey, items: next });
    }, (reason) => {
      if (!live) return;
      const error = reason === "youtube-music-not-connected" && personalLibrary ? "sign-in"
        : reason === "youtube-music-consent" ? "consent" : "catalogue";
      if (personalLibrary && (error === "sign-in" || error === "consent")) setLibraryAvailable(false);
      setResult({ key: requestKey, items: EMPTY_ITEMS, error });
    });
    return () => { live = false; };
  }, [active, browsePath, browseQuery, canBrowse, personalLibrary, requestKey, source]);

  const nodes = () => Array.from(shell.current?.querySelectorAll<HTMLElement>("[data-youtube-focus]:not(:disabled)") ?? []);
  const focusKey = (node?: HTMLElement) => node?.dataset.youtubeFocus;
  useEffect(() => {
    if (!active || keyboard || pending) return;
    const available = nodes();
    const prior = returnedFrom.current && available.find((node) => focusKey(node) === returnedFrom.current);
    if (prior) { returnedFrom.current = null; window.requestAnimationFrame(() => prior.focus({ preventScroll: true })); }
    const next = prior || available.find((node) => focusKey(node) === focused)
      || (collection ? available.find((node) => node.dataset.youtubeFocus === "featured") : undefined)
      || (searching && query ? available.find((node) => node.matches(".music-provider-item")) : undefined) || available[0];
    const id = focusKey(next);
    if (id && id !== focused) setFocused(id);
  }, [active, attempt, error, focused, items, keyboard, pending, scene]);

  function changeSection(next: Section) {
    if (next === section && !collection) return;
    returnedFrom.current = null;
    searchReturn.current = null;
    setCollection(null);
    setCollectionHistory([]);
    setShowAllTracks(false);
    setFocused(next === "search" ? "search" : next === "library" ? "filter:" + libraryFilter : "play");
    setSection(next);
    viewport.current?.scrollTo({ top: 0, behavior: "instant" });
  }

  function openSearch() {
    if (section !== "search" || collection) {
      const previous = { section, collection, history: collectionHistory, focus: focused };
      changeSection("search");
      searchReturn.current = previous;
    }
    setFocused("search");
    setKeyboard(true);
  }

  function itemKey(item: YouTubeMusicItem) {
    return `${item.kind}:${item.id}`;
  }

  function back() {
    if (showAllTracks) {
      setShowAllTracks(false);
      setFocused("all-tracks");
      return true;
    }
    if (collection) {
      const previous = collectionHistory.at(-1);
      returnedFrom.current = previous?.focus ?? itemKey(collection);
      setCollection(previous?.item ?? null);
      setCollectionHistory(collectionHistory.slice(0, -1));
      setFocused("");
      return true;
    }
    if (section === "home") return false;
    const previous = section === "search" ? searchReturn.current : null;
    changeSection(previous?.section ?? "home");
    if (previous) {
      setCollection(previous.collection);
      setCollectionHistory(previous.history);
      returnedFrom.current = previous.focus;
    }
    return true;
  }

  function open(item: YouTubeMusicItem) {
    if (opening.current) return;
    opening.current = true;
    void youtubeMusicOpen(item.path, items.filter((entry) => entry.kind === "track")).then(() => setPlaybackRevision((previous) => previous + 1),
      () => toast(t("Could not open YouTube Music"), "warn")).finally(() => { opening.current = false; });
  }

  function activateItem(item: YouTubeMusicItem, id: string) {
    if (item.kind === "track") return open(item);
    setCollectionHistory([...collectionHistory, { item: collection, focus: id }]);
    setFocused("");
    setCollection(item);
    viewport.current?.scrollTo({ top: 0, behavior: "instant" });
  }

  function submit(value: string) {
    const next = value.trim();
    setKeyboard(false);
    if (!next || (next === query && !error)) return;
    if (next === query) setAttempt((before) => before + 1);
    setQuery(next);
    setShowAllTracks(false);
    setFocused("");
    viewport.current?.scrollTo({ top: 0, behavior: "instant" });
  }

  useInput((action) => {
    if (action === "b") return back();
    if (action === "y") return openSearch();
    if (action === "x" && session?.title) return transport("toggle");
    if (action === "lb" || action === "rb") {
      if (collection) return "edge";
      const next = sections[sections.findIndex(({ id }) => id === section) + (action === "lb" ? -1 : 1)];
      return next ? changeSection(next.id) : "edge";
    }
    const eligible = nodes();
    const current = eligible.find((node) => focusKey(node) === focused) ?? eligible[0];
    if (action === "a") {
      if (!current) return "edge";
      if (current.getAttribute("aria-disabled") === "true") return "silent";
      if (current === field.current) { setKeyboard(true); return; }
      current.focus({ preventScroll: true });
      current.click();
      return;
    }
    if (action !== "up" && action !== "down" && action !== "left" && action !== "right") return false;
    return moveMusicFocus(eligible, current, action, field.current, viewport.current, (item) => setFocused(focusKey(item)!));
  }, Layer.view + 1, active && !keyboard);
  const hints: Hint[] = [
    ...(!collection ? [[["lb", "rb"], "Tabs"] as Hint] : []), ["a", "Select"], ["y", "Search"],
    ...(collection || showAllTracks || section !== "home" ? [["b", "Back"] as Hint] : []),
    ...(session?.title ? [["x", "Play / pause"] as Hint] : []),
  ];
  useHints(hints, Layer.view + 1, active && !keyboard);

  const attributes = (id: string) => ({
    "data-focus-key": id,
    "data-youtube-focus": id,
    onFocus: () => setFocused(id),
  });
  const itemArt = (item: YouTubeMusicItem) => <span className={`music-provider-item-art${item.kind === "artist" ? " spotify-portrait" : ""}`}
    aria-hidden="true">
    <AsterIcon name={item.kind === "artist" ? "artist" : "music"} />
    {<Img srcs={[item.kind === "artist" ? images[artistImageKey(item.title)]?.portrait : undefined, item.portrait, item.art].filter((src): src is string => !!src)} />}
    <span className="cover-gloss" /><span className="cover-shine" />
  </span>;
  const itemButton = (item: YouTubeMusicItem, trackRow = false, prefix = "") => {
    const id = prefix ? prefix + ":" + itemKey(item) : itemKey(item);
    return <button type="button" key={id}
      data-music-kind={item.kind} className={`aster-row music-provider-item${trackRow ? " is-track-result" : ""}${focused === id ? " is-focused" : ""}`}
      {...attributes(id)} onClick={() => activateItem(item, id)}>
      {itemArt(item)}
      <strong>{item.title}</strong>
      {item.subtitle && <small>{item.subtitle}</small>}
    </button>;
  };
  const button = (id: string, label: string, run: () => void, icon?: ReactNode) => <SetupAction compact focused={focused === id}
    {...attributes(id)} onClick={run}>{icon}{t(label)}</SetupAction>;
  const retry = () => setAttempt((count) => count + 1);
  const manageLibraryAccess = () => {
    reopenPersonalLibrary = true;
    openAsterSettings("accounts", "acc-youtubeMusic");
  };
  const feature = (item: YouTubeMusicItem, play?: YouTubeMusicItem) => {
    const artist = item.kind === "artist";
    const details = <>
      {item.subtitle && <p>{item.subtitle}</p>}
      {items[0]?.description && <p className="spotify-feature-description">{items[0].description}</p>}
      <div className="spotify-feature-actions" {...topActionScroll(viewport)}>
        {play ? button("featured", "Play music", () => open(play), <MusicTransportIcon name="play" />)
          : !collection && button("featured", "Open", () => activateItem(item, "featured"))}
        {artist && button("artist-images", "Artist images", () => setEditingArtist(item.title), <AsterIcon name="artist" />)}
      </div>
    </>;
    return artist ? <ArtistHeader title={item.title} hasImage={!!(images[artistImageKey(item.title)]?.background || items[0]?.background || item.art)}>{details}</ArtistHeader>
      : <header className="music-bp-collection music-bp-album spotify-collection-header" data-group-kind={item.kind}>
          {itemArt(item)}<div className="music-bp-collection-copy"><h2>{item.title}</h2>{details}</div></header>;
  };
  const shelf = (label: string, entries: YouTubeMusicItem[], homeSection = false) => entries.length > 0 &&
    <section key={label} className="music-provider-result-group spotify-section" aria-label={homeSection ? label : t(label)}>
      <h2>{homeSection ? label : t(label)}</h2>
      <ShelfRail homeLayout className="spotify-shelf" focusKey={focused}>{entries.map((item) => itemButton(item, false, homeSection ? label : ""))}</ShelfRail>
    </section>;
  const home = section === "home" && !collection;
  const homeSections = new Map<string, YouTubeMusicItem[]>();
  if (home) for (const item of items) {
    if (!item.section) continue;
    const entries = homeSections.get(item.section);
    if (entries) entries.push(item);
    else homeSections.set(item.section, [item]);
  }
  return <>
    {collection && collection.kind !== "artist" && <ArtistBackdrop viewport={viewport} variant={items[0]?.background ? "background" : "cover"}
      sources={[items[0]?.background, collection.art]} />}
    {collection?.kind === "artist" && <ArtistBackdrop viewport={viewport} sources={[collection.kind === "artist" ? images[artistImageKey(collection.title)]?.background : undefined, items[0]?.background, collection.art]} />}
    <main ref={shell} className="aster-tab-page music-bp music-provider music-provider-browse" aria-label={SERVICE}
      data-music-provider="youtubeMusic" data-youtube-section={section}>
      {!collection && <SectionRibbon active={active && !keyboard} items={sections.map(({ id, label }) => ({ id, label: t(label) }))}
        value={section} label={t("Tabs")} onSelect={changeSection} showAll />}
      <SetupScroll className="music-provider-scroll music-provider-catalog music-provider-page-scroll" frameClassName="is-panel-list music-provider-page-frame" viewportRef={viewport} label={SERVICE}>
        {home && <div style={{display:"contents"}} {...topActionScroll(viewport)}><MusicProviderPlayer provider="youtubeMusic" session={session} focused={focused}
          active={active && !keyboard} focusProps={attributes} onControl={transport} onFullscreen={openYouTubeMusicStage} /></div>}
        {!collection && section === "search" && <div style={{display:"contents"}} {...topActionScroll(viewport)}><AsterSearchField ref={field} focused={focused === "search"} {...attributes("search")}
          aria-label={t("Search YouTube Music")} placeholder={t("Search YouTube Music")} value={searchDraft}
          onChange={(event) => setSearchDraft(event.target.value)} submit={() => submit(searchDraft)} submitLabel={t("Search")} /></div>}
        {personalLibrary && libraryAvailable && <header className="spotify-library-heading">
          <h1>{t("Library")}</h1>
          <div className="spotify-library-filters" {...topActionScroll(viewport)} role="group" aria-label={t("Library")}>
            {([searchKinds[3], searchKinds[0], searchKinds[1], searchKinds[2]] as const).map(([kind, label]) =>
              <button key={kind} type="button" className={`filter${libraryFilter === kind ? " is-active" : ""}${focused === "filter:" + kind ? " is-focused" : ""}`}
                aria-pressed={libraryFilter === kind} {...attributes("filter:" + kind)} onClick={() => setLibraryFilter(kind)}>
                {t(label)}
              </button>)}
          </div>
        </header>}

        {canBrowse && (pending ? <p className="music-provider-message" role="status" aria-label={t("Loading…")}><AsterLoader decorative delay={200} /></p>
          : error === "sign-in" || (error === "consent" && personalLibrary) ? <div className="music-provider-error">
          <p role="status">{t("Sign in with Google to see your saved music.")}</p>
          {button("account-settings", "Connect YouTube Music", manageLibraryAccess)}
        </div> : error ? <div className="music-provider-error">
          <p role="alert">{t(error === "consent" ? "YouTube Music is asking for confirmation to display this page." : "Could not load YouTube Music")}</p>
          {error === "consent" ? button("consent", "Continue", () => { void youtubeMusicConsent().then(done => { if (done) retry(); }).catch(() => toast(t("Could not open YouTube Music"), "warn")); }) : button("retry", "Retry", retry)}
        </div> : items.length && (!home || homeSections.size) ? home ? [...homeSections].map(([label, entries]) => shelf(label, entries, true)) : searching ? searchGroups.map(({ kind, label, entries, more }) => <section key={kind}
          className="music-provider-result-group" aria-label={t(label)}>
          <h2>{t(label)}</h2>
          <div className={kind === "track" ? "music-provider-track-results" : "music-provider-grid"}>
            {entries.map((item) => itemButton(item, kind === "track"))}
          </div>
          {more && <SetupAction compact focused={focused === "all-tracks"} {...attributes("all-tracks")} onClick={() => {
            setShowAllTracks(true);
            setFocused(itemKey(entries[0]));
            viewport.current?.scrollTo({ top: 0, behavior: "instant" });
          }}>{t("Show all tracks")}</SetupAction>}
        </section>) : <>
          {collection && feature(collection, kinds[0].entries[0])}
          {kinds.filter(({kind}) => !personalLibrary || kind === libraryFilter).map(({kind,label,entries}) => {
            if (!entries.length) return null;
            if (!personalLibrary && kind !== "track") return shelf(label, entries);
            return <section key={kind} className="music-provider-result-group spotify-section" aria-label={t(label)}>
              <h2>{t(label)}</h2><div className={kind === "track" ? "music-provider-track-results spotify-track-list" : "music-provider-grid"}>
                {entries.map(item => itemButton(item,kind === "track"))}
              </div></section>;
          })}
          {personalLibrary && !kinds.find(({kind}) => kind === libraryFilter)?.entries.length && <p role="status">{t("No music found")}</p>}
        </> : home ? <div className="music-provider-error">
          <p role="status">{t("YouTube Music returned no Home content.")}</p>
          {button("retry", "Retry", retry)}
        </div> : <>
          {collection && feature(collection)}
          <p className="music-provider-message" role="status">{t(personalLibrary ? "Your YouTube Music library is empty." : searching ? "No matches" : "No music found")}</p>
        </>)}
      </SetupScroll>
    </main>
    {editingArtist && <ArtistImagesDialog artist={editingArtist} onClose={() => setEditingArtist(undefined)} />}
    {keyboard && <InlineKeyboard search field={field} value={searchDraft} onChange={setSearchDraft} onConfirm={submit} onCancel={() => setKeyboard(false)} />}
  </>;
}
