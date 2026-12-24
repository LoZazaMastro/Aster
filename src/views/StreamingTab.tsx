import { runtimeSeconds } from "../cinemaDuration";
import { AsterLoader } from "../components/AsterLoader";
import { activityOrigin, rememberActivityOrigin, type ActivityOrigin } from "../activityFlights";
import { memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { CinemaLibraryPoster } from "../components/CinemaLibraryPoster";
import { AsterState } from "../design";
import { AsterSearching } from "../components/AsterSearching";
import { useServiceLinks } from "../serviceLinks";
import { adoptLegacyCinemaLibrary, readCinemaAccount, saveCinemaAccount } from "../cinemaState";
import { AnimatePresence, motion, useIsPresent, useReducedMotion, type HTMLMotionProps } from "motion/react";
import { api, toSrc } from "../api";
import { scrollGridTarget, scrollGridTo, stopGridScroll, topActionScroll } from "../hooks";
import { useScreenEntry } from "../motion";
import { patchAster } from "../aster";
import { cinemaAccountLibrary, cinemaAccountLibrarySet, cinemaAccountProgress, cinemaTorrentMediaUrl, stremioAddons, stremioStatus, type CinemaAccountEntry } from "../asterApi";
import { AsterSearchField } from "../components/AsterSearchField";
import { addCinemaDownload, actCinemaDownload, cinemaDownloadJobs, cinemaDownloadTelemetry, cinemaDownloadsAvailable, cinemaEpisodeDownload, cinemaId, cinemaLibrarySorts, cinemaSeekIntervals, cinemaShoulderSeekIntervals, readCinemaHistory, readCinemaLibrary, readCinemaWatched, relocateCinemaDownloads, saveCinemaHistory, saveCinemaLibrary, saveCinemaWatched, useCinemaDownloadActivity, type CinemaDownload, type CinemaDownloadRequest, type CinemaHistory, type CinemaItem } from "../cinemaState";
import imdbLogo from "../assets/imdb.png";
import { arrangeCinemaSections, publishCinemaSections } from "../cinemaSections";
import { AsterIcon } from "../components/AsterIcon";
import { CinemaDownloadActions } from "../components/CinemaDownloadActions";
import { CinemaSourceRow } from "../components/CinemaSourceRow";
import { CinemaTabOptions } from "../components/CinemaTabOptions";
import { FolderPicker } from "../components/FolderPicker";
import { FilterRibbon } from "../components/FilterRibbon";
import { SectionRibbon } from "../components/SectionRibbon";
import { useHints, type Hint } from "../components/Hints";
import { CinemaArt, artworkPixels, preloadArtwork } from "../components/CinemaArt";
import { BackdropLoadingWaves } from "../components/SpotifyArtwork";
import { InlineKeyboard } from "../components/InlineKeyboard";
import { SetupScroll } from "../components/SetupScroll";
import { ShelfRail } from "../components/ShelfRail";
import { Layer, navigationScrollBehavior, useInput } from "../input";
import { language, t } from "../i18n";
import { cinemaText as c } from "../locales/cinema";
import { toast, useStore } from "../store";
import { CINEMETA, cachedPublicCatalog, cachedPublicManifest, cachedTitleMetadata, getCatalog, getCatalogPage, getManifest, getTitleMetadata, getStreams, getSubtitles, resumeTime, safeMediaUrl, stremioArtwork, type Catalog, type CatalogFacet, type CatalogPage, type Manifest, type Meta, type Stream, type Subtitle, type TitleMetadataResult, type Video } from "../stremio";
import { nextCinemaFocus } from "./cinemaFocus";
import { cinemaStreamDetails } from "./cinemaStreamDetails";
import "./cinema.css";
import "./streaming-tab.css";
import { CinemaLoading, CinemaPlayer, type CinemaArtwork, type CinemaPlaying } from "./CinemaPlayer";
import { CinemaBackdropTrailer, CinemaCollection, CinemaPeople, CinemaReviews, creditPeople, trailerId, useNamedPeople, usePersonTitles, useTitleExtras, type CreditedPerson, type CinemaSagaPart } from "./CinemaExtras";

const defaultAddons = [CINEMETA];
const cinemetaManifestId = "com.linvo.cinemeta";
const featuredCatalogs = [
  ["movie", "top", "Popular films"], ["movie", "year", "New films"], ["movie", "imdbRating", "Featured films"],
  ["series", "top", "Popular series"], ["series", "year", "New series"], ["series", "imdbRating", "Featured series"],
] as const;
const sections = ["home", "discover", "search", "library", "downloads"] as const;
type Section = typeof sections[number];
/** "sources": the playback sources of one episode of a series, opened from its row on the detail page. */
type Detail = "detail" | "sources" | "player";
type EpisodeSeason = number | null;
type SourceResult = { key: string; streams: Stream[]; subtitles: Subtitle[]; error?: boolean };

/** One season's episodes. Leaving, it fades out and is out of the focus order and the accessibility tree.
 *  It arrives with the list's own CSS fade; one called back while still leaving fades back in from where it is. */
const EPISODE_LIST_EASE = [.333, 0, .667, 1] as const;
function EpisodeList({ id, className = "cinema-episode-list", ...props }: HTMLMotionProps<"div">) {
  const present = useIsPresent();
  return <motion.div {...props} className={className} id={present ? id : undefined} inert={!present}
    data-leaving={!present || undefined} initial={false} animate={{ opacity: 1, transition: { duration: .28, ease: EPISODE_LIST_EASE } }}
    exit={{ opacity: 0, transition: { duration: .2, ease: EPISODE_LIST_EASE } }} />;
}

function revealCinemaFocus(viewport: HTMLElement, target: HTMLElement, minimumInset = 0, retarget = false) {
  if (target.closest("[data-top-action-scroll]")) {
    if (viewport.scrollTop) viewport.scrollTo({ top: 0, behavior: "smooth" });
    return;
  }
  const bounds = viewport.getBoundingClientRect();
  const item = target.getBoundingClientRect();
  const { scrollPaddingTop, scrollPaddingBottom } = getComputedStyle(viewport);
  const insetTop = Math.max(minimumInset, Number.parseFloat(scrollPaddingTop) || 0);
  const insetBottom = Math.max(minimumInset, Number.parseFloat(scrollPaddingBottom) || 0);
  const top = bounds.top + insetTop;
  const bottom = bounds.bottom - insetBottom;
  const projected = retarget ? scrollGridTarget(viewport) : viewport.scrollTop;
  const shift = viewport.scrollTop - projected;
  const itemTop = item.top + shift;
  const delta = itemTop < top || item.height > bottom - top
    ? itemTop - top : Math.max(0, item.bottom + shift - bottom);
  if (Math.abs(delta) <= 1) return;
  const behavior = navigationScrollBehavior(matchMedia("(prefers-reduced-motion: reduce)").matches);
  if (retarget) scrollGridTo(viewport, projected + delta, behavior);
  else viewport.scrollTo({ top: Math.max(0, projected + delta), behavior });
}

function seasonOf(video: Video): EpisodeSeason {
  const number = video.season;
  return typeof number === "number" && Number.isSafeInteger(number) && number >= 0 ? number : null;
}

function seasonLabel(number: EpisodeSeason) {
  return number === null ? c("Unassigned season") : number === 0 ? c("Specials") : `${c("Season")} ${number}`;
}

function seasonTabId(number: EpisodeSeason) {
  return number === null ? "unassigned" : String(number);
}

function episodeNumber(video: Video) {
  return [video.episode, video.number].find((number) => typeof number === "number" && Number.isInteger(number) && number > 0);
}

function episodeLabel(video: Video) {
  const number = episodeNumber(video);
  return number === undefined ? c("Episode") : `${c("Episode")} ${number}`;
}

function episodeDate(video: Video) {
  const date = typeof video.released === "string" && /^\d{4}-\d{2}-\d{2}/.test(video.released) ? video.released.slice(0, 10) : "";
  const time = Date.parse(date);
  if (!Number.isFinite(time)) return undefined;
  // The month as the language writes it («15 nov 2021»), not capitalised like the clock's dates.
  return { date, label: new Intl.DateTimeFormat(language(), { dateStyle: "medium", timeZone: "UTC" }).format(time) };
}
/** The add-ons write «119 min» whatever the language: the unit is said in the interface's. Anything else stays as it came. */
function runtimeText(value: string | undefined) {
  const minutes = value?.match(/^\s*(\d+)\s*min\.?\s*$/i)?.[1];
  return minutes ? t("{n} min", { n: Number(minutes) }) : value?.trim() || undefined;
}
/** An episode's running time: its own when the add-on gives one, otherwise the series' usual length. */
function episodeRuntime(video: Video, meta: Meta) {
  const value = video.runtime ?? meta.runtime;
  if (typeof value === "number") return Number.isFinite(value) && value > 0 ? t("{n} min", { n: Math.round(value) }) : undefined;
  return runtimeText(value);
}

/** "Episode 3 · 54 min · 14 Oct 2026": the date only when the add-on gives one. */
function episodeFacts(video: Video, meta: Meta, withSeason = false) {
  return [withSeason ? seasonLabel(seasonOf(video)) : undefined, episodeLabel(video), episodeRuntime(video, meta), episodeDate(video)?.label]
    .filter(Boolean).join(" · ");
}

const episodeOverview = (video: Video) => (video.overview || video.description)?.trim();

function EpisodeThumbnail({ video, meta }: { video: Video; meta: Meta }) {
  return <span className="cinema-episode-thumbnail" aria-hidden="true">
    <AsterIcon name="video" />
    <CinemaArt sources={(pixels) => [safeMediaUrl(video.thumbnail), stremioArtwork(meta.background, "background", pixels)]} />
  </span>;
}

/** The sources page of an episode: the series' logo, the episode's name, its facts and its synopsis. */
function EpisodeHeading({ video, meta, logoAbsent }: { video: Video; meta: Meta; logoAbsent: boolean }) {
  const overview = episodeOverview(video);
  return <article className="cinema-title-info cinema-title-detail cinema-title-episode" aria-label={`${meta.name} · ${video.title || episodeLabel(video)}`}>
    <div className="cinema-title-copy">
      <TitleName meta={meta} logoAbsent={logoAbsent} />
      <h2 className="cinema-episode-title">{video.title || episodeLabel(video)}</h2>
      <p className="cinema-title-facts">{episodeFacts(video, meta, true)}</p>
      {overview && <p className="cinema-title-description">{overview}</p>}
    </div>
  </article>;
}

/** Pictures already downloaded and decoded: they can be shown from the first frame. */
const decodedArtwork = new Set<string>();
const decodingArtwork = new Map<string, Promise<boolean>>();
function decodeArtwork(url: string | null | undefined): Promise<boolean> {
  if (!url) return Promise.resolve(false);
  if (decodedArtwork.has(url)) return Promise.resolve(true);
  const pending = decodingArtwork.get(url);
  if (pending) return pending;
  const image = new Image();
  image.decoding = "async";
  image.src = url;
  // A picture that never answers does not hold the hero back for ever.
  let timer: number;
  const timeout = new Promise<boolean>((resolve) => { timer = window.setTimeout(() => resolve(false), 6000); });
  const decoded = Promise.race([image.decode().then(() => image.naturalWidth > 8, () => false), timeout]).then((ok) => {
    window.clearTimeout(timer);
    decodingArtwork.delete(url);
    if (ok) {
      if (decodedArtwork.size > 240) decodedArtwork.delete(decodedArtwork.values().next().value!);
      decodedArtwork.add(url);
    }
    return ok;
  });
  decodingArtwork.set(url, decoded);
  return decoded;
}

type Hero = { key: string; details?: TitleMetadataResult | null };
const heroFade = () => matchMedia("(prefers-reduced-motion: reduce)").matches ? .12 : .32;

const NO_STREAMS: Stream[] = [];
// The backdrop is two thirds of the screen wide.
const backdropPixels = typeof window === "undefined" ? 1920 : Math.ceil(window.screen.width * 2 / 3 * (window.devicePixelRatio || 1));
const NO_SUBTITLES: Subtitle[] = [];
type Addon = { url: string; manifest: Manifest };
type Shelf = { addon: Addon; catalog: Catalog; facet?: CatalogFacet };
type ShelfContent = { shelf: Shelf; items: CinemaItem[]; nextOffset: number | null };
type Discovery = ShelfContent & { key: string; failed?: boolean };
type TransientTask = { cancelled: boolean; request: Promise<CinemaDownload>; timer?: number; deadline?: number };
let transientCleanup: Promise<void> = Promise.resolve();
const labels: Record<Section, string> = { home: "Home", discover: "Discover", search: "Search", library: "Library", downloads: "Downloads" };
const downloadStatus = { queued: "Queued", resolving: "Resolving", downloading: "Downloading", paused: "Paused", complete: "Completed", error: "Download error" };
const homeBatchSize = 4;
const shelfId = (shelf: Shelf) => JSON.stringify([shelf.addon.manifest.id, shelf.catalog.type, shelf.catalog.id, shelf.facet]);
const shelfResourceId = (shelf: Shelf) => JSON.stringify([shelf.addon.url, shelfId(shelf)]);
const isPriorityCollection = (name: string) => /\b(featured|trending|popular|new|netflix|in evidenza|più popolari|novità)\b/i.test(name.replace(/[_-]+/g, " "));
const kindLabel = (kind: string) => c(kind === "series" ? "Series" : "Films");
const homeRailId = (focus: string) => focus.startsWith("history:") ? "history" : focus.slice(0, focus.lastIndexOf("|"));

function catalogFacet(catalog: Catalog) {
  const supported = catalog.extra?.flatMap((entry) =>
    (entry.name === "genre" || entry.name === "category") && entry.options?.length ? [{ name: entry.name as CatalogFacet["name"], options: entry.options, required: !!entry.isRequired }] : []) ?? [];
  return supported.find((entry) => entry.required) ?? supported[0];
}

/** Cinemeta's "New" catalog asks for a year: Home shows its latest year as "New films" / "New series". */
const isCinemetaNew = (shelf: Shelf) => shelf.addon.manifest.id === cinemetaManifestId && (shelf.catalog.id === "year" || shelf.catalog.id === "new");

/** Home's order: Cinemeta's popular films and series, then its new ones, then its featured ones,
 *  then every other collection in the order the add-ons list them. */
const homeOrder = [["movie", "top"], ["series", "top"], ["movie", "new"], ["series", "new"], ["movie", "imdbRating"], ["series", "imdbRating"]];
function homeRank(shelf: Shelf) {
  if (shelf.addon.manifest.id !== cinemetaManifestId) return homeOrder.length;
  const id = isCinemetaNew(shelf) ? "new" : shelf.facet ? "" : shelf.catalog.id;
  const rank = homeOrder.findIndex(([type, catalog]) => type === shelf.catalog.type && catalog === id);
  return rank < 0 ? homeOrder.length : rank;
}

function catalogLabel(shelf: Shelf) {
  if (shelf.addon.manifest.id === cinemetaManifestId && (!shelf.facet || isCinemetaNew(shelf))) {
    if (isCinemetaNew(shelf)) return c(shelf.catalog.type === "series" ? "New series" : "New films");
    const featured = featuredCatalogs.find(([type, id]) => type === shelf.catalog.type && id === shelf.catalog.id);
    if (featured) return c(featured[2]);
  }
  const category = kindLabel(shelf.catalog.type);
  const name = shelf.catalog.name?.trim() || shelf.addon.manifest.name;
  return [name, shelf.facet?.value, category].filter(Boolean).join(" · ");
}

function distinct(items: CinemaItem[]) {
  const seen = new Set<string>();
  return items.filter((item) => {
    const id = cinemaId(item);
    if (seen.has(id)) return false;
    seen.add(id);
    return true;
  });
}

function rankSearchResults(items: CinemaItem[], query: string) {
  const normalize = (value: string) => value.normalize("NFKD").toLowerCase().replace(/\p{M}/gu, "")
    .replace(/[^\p{L}\p{N}]+/gu, " ").trim();
  const needle = normalize(query);
  if (!needle) return distinct(items);
  const terms = needle.split(" ");
  const score = (name: string) => {
    const title = normalize(name);
    if (title === needle) return 0;
    if (title.startsWith(needle + " ")) return 1;
    if ((" " + title + " ").includes(" " + needle + " ")) return 2;
    const words = title.split(" ");
    if (terms.every((term) => words.some((word) => word.startsWith(term)))) return 3;
    return title.includes(needle) ? 4 : 5;
  };
  // Keep the provider's order among equally relevant titles, including results from its aliases.
  return distinct(items.map((item) => ({ item, rank: score(item.meta.name) }))
    .sort((a, b) => a.rank - b.rank).map(({ item }) => item));
}

function mediaItems(metas: Meta[], shelf: Shelf): CinemaItem[] {
  return metas.map((meta) => ({ meta: { ...meta, type: meta.type || shelf.catalog.type }, addon: shelf.addon.url }));
}

function appendCatalogPage(shelf: Shelf, page: CatalogPage, previous: CinemaItem[] = []): ShelfContent {
  const items = distinct([...previous, ...mediaItems(page.items, shelf)]);
  // Some add-ons accept "skip" but keep returning the first page. Stop at a repeated page.
  return { shelf, items, nextOffset: items.length > previous.length ? page.nextOffset : null };
}

function homeShelves(addons: Addon[]) {
  return addons.flatMap((addon) => (addon.manifest.catalogs ?? [])
    .filter((catalog) => ["movie", "series"].includes(catalog.type))
    .flatMap((catalog): Shelf[] => {
      const facet = catalogFacet(catalog);
      const required = catalog.extra?.filter((entry) => entry.isRequired) ?? [];
      const basic = required.length ? [] : [{ addon, catalog }];
      if (!facet || !required.every((entry) => entry.name === facet.name)) return basic;
      const names = facet.options.filter(isPriorityCollection);
      const values = names.length ? names : facet.required ? facet.options.slice(0, 1) : [];
      const collections = values.map((value) => ({ addon, catalog, facet: { name: facet.name, value } }));
      return [...basic, ...collections];
    }))
    // Stable: equal ranks keep the add-ons' order.
    .map((shelf, index) => ({ shelf, index })).sort((a, b) => homeRank(a.shelf) - homeRank(b.shelf) || a.index - b.index)
    .map(({ shelf }) => shelf);
}

function warmHome(configured: string[]): ShelfContent[] {
  const addons = configured.flatMap((url) => {
    const manifest = cachedPublicManifest(url);
    return manifest ? [{ url, manifest }] : [];
  });
  return homeShelves(addons).slice(0, homeBatchSize * 2).flatMap((shelf) => {
    const page = cachedPublicCatalog(shelf.addon.url, shelf.catalog, shelf.facet);
    return page ? [appendCatalogPage(shelf, page)] : [];
  });
}

function actionClass(selected: boolean, base: string) {
  return `${base}${selected ? " is-focused" : ""}`;
}

function TorrentDetails({ job }: { job: CinemaDownload }) {
  const progress = job.status !== "complete" && job.total ? Math.floor(100 * job.received / job.total) : undefined;
  const number = new Intl.NumberFormat(language(), { maximumFractionDigits: 1 });
  const bytes = (value: number) => value >= 1048576 ? `${number.format(value / 1048576)} MB` : `${number.format(Math.ceil(value / 1024))} KB`;
  const remaining = job.status === "downloading" && job.total && job.speed
    ? Math.max(0, Math.ceil((job.total - job.received) / job.speed)) : 0;
  const eta = remaining ? `${Math.floor(remaining / 60)}:${String(remaining % 60).padStart(2, "0")}` : null;
  return <small>{[
    c(downloadStatus[job.status]), progress === undefined ? undefined : `${progress}%`,
    job.total && (job.status === "complete" ? bytes(job.total) : `${bytes(job.received)} / ${bytes(job.total)}`),
    job.status === "downloading" && job.speed ? `${bytes(job.speed)}/s` : undefined, eta && `${c("Time remaining")} ${eta}`,
    job.peers ? `${job.peers.connected} ${c("Connected peers")} · ${job.peers.seeders} ${c("Seeders")}` : undefined,
    job.peers?.uploaded ? c("Uploaded") + ` ${bytes(job.peers.uploaded)}` : undefined,
  ].filter(Boolean).join(" · ")}</small>;
}

/** A download's picture. The copy saved with the download is the size the add-on listed, often
 *  metahub's 300 px "small" poster; online, the provider's size that covers the tile comes first and
 *  the saved copy stays the offline fallback. */
function downloadArtwork(job: CinemaDownload, forEpisode: boolean, pixels: number) {
  const local = (path?: string) => path ? toSrc(path) : null;
  const poster = safeMediaUrl(job.media?.poster);
  // The gallery's covers are few and large: always the provider's largest poster, as Stremio Plus does.
  const sharper = stremioArtwork(job.media?.poster, "poster", Math.max(pixels, 780));
  const posters = sharper && sharper !== poster ? [sharper, local(job.artwork?.poster), poster] : [local(job.artwork?.poster), poster];
  return forEpisode ? [local(job.artwork?.thumbnail), safeMediaUrl(job.media?.thumbnail), ...posters] : posters;
}

function DownloadArtwork({ job, forEpisode = false, eager = false }: { job: CinemaDownload; forEpisode?: boolean; eager?: boolean }) {
  return <span className={`cinema-download-art${forEpisode ? " is-episode" : ""}`}>
    <AsterIcon name="video" />
    <CinemaArt eager={eager} sources={(pixels) => downloadArtwork(job, forEpisode, pixels)} />
  </span>;
}

/** The selected title's background, as Stremio Plus draws it (src/home_ui.cpp, hero_picture and
 *  paint_hero): a 16:9 picture two thirds of the screen wide, anchored to the right edge below the
 *  header, showing its top 440 of 720 rows, fading in from the top, out towards the bottom and the
 *  right edge, and into the page colour across its left 73 %. One instance serves Home, the detail
 *  page and the sources page, so moving between them never restarts it; a new title cross-fades. */
function CinemaHeroBackdrop({ source, shown, active, homePending, trailer }: {
  source: string | null; shown: boolean; active: boolean; homePending?: boolean; trailer?: string;
}) {
  const [result, setResult] = useState<{ source: string; ready: boolean }>();
  const trailerAudio = useStore((s) => s.settings?.aster?.cinemaTrailerAudio) !== false;
  const cached = !!source && decodedArtwork.has(source);
  const settled = result?.source === source;
  const artwork = source && (cached || (settled && result.ready)) ? source : undefined;
  const waiting = active && shown && homePending !== undefined && !artwork
    && (homePending || (!!source && !settled));
  const reduceMotion = useReducedMotion();
  useEffect(() => {
    if (!source) { setResult(undefined); return; }
    if (!active || !shown || cached) return;
    let current = true;
    void decodeArtwork(source).then((ready) => { if (current) setResult({ source, ready }); });
    return () => { current = false; };
  }, [active, shown, source, cached]);

  return <div className="cinema-hero-backdrop" data-shown={shown || undefined} aria-hidden="true">
    <div className="cinema-hero-frame">
      <BackdropLoadingWaves waiting={waiting} className="cinema-hero-waves" />
      <AnimatePresence>
        {artwork && <motion.div key={artwork} className="cinema-hero-art" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
          exit={{ opacity: 0 }} transition={{ duration: reduceMotion ? .12 : .32, ease: "easeOut" }}>
          <img className="cinema-hero-image" src={artwork} alt="" draggable={false} />
        </motion.div>}
      </AnimatePresence>
      <CinemaBackdropTrailer id={artwork ? trailer : undefined} active={active && shown} audio={trailerAudio} />
    </div>
  </div>;
}

/** Composites light behind dark painted pixels, including images from hosts without CORS. */
function CinemaLogoGlow() {
  return <svg width="0" height="0" className="cinema-logo-filter" aria-hidden="true">
    <filter id="aster-cinema-logo-glow" x="-35%" y="-35%" width="170%" height="170%" colorInterpolationFilters="sRGB">
      <feColorMatrix in="SourceGraphic" type="matrix" result="lowLight"
        values="0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  -.638 -2.146 -.216 0 1" />
      <feComposite in="lowLight" in2="SourceAlpha" operator="in" result="darkShape" />
      <feGaussianBlur in="darkShape" stdDeviation="5" result="softShape" />
      <feFlood floodColor="#f4f4f1" floodOpacity=".42" result="softLight" />
      <feComposite in="softLight" in2="softShape" operator="in" result="softGlow" />
      <feMorphology in="darkShape" operator="dilate" radius="1.4" />
      <feGaussianBlur stdDeviation="1.3" result="edgeShape" />
      <feFlood floodColor="#f4f4f1" floodOpacity=".52" result="edgeLight" />
      <feComposite in="edgeLight" in2="edgeShape" operator="in" result="edgeGlow" />
      <feMerge><feMergeNode in="softGlow" /><feMergeNode in="edgeGlow" /><feMergeNode in="SourceGraphic" /></feMerge>
    </filter>
  </svg>;
}

/** The logo and the name share a fixed slot, so the lines below stay in place as the logo arrives. */
function TitleName({ meta, logoAbsent }: { meta: Meta; logoAbsent: boolean }) {
  const logo = safeMediaUrl(meta.logo);
  const [decoded, setDecoded] = useState<string>();
  // Andrea, 14 Dec: while the logo is on its way the slot stays empty: the name in letters showed for an instant
  // and then turned into the logo. The name is written only when there is no logo to wait for: the title has
  // none, its picture cannot be had, or nothing has come after a few seconds.
  const [failed, setFailed] = useState<string>();
  const [late, setLate] = useState<string>();
  const wait = logo ?? meta.id;
  useEffect(() => {
    const timer = window.setTimeout(() => setLate(wait), 4000);
    return () => window.clearTimeout(timer);
  }, [wait]);
  const status = logo && decoded === logo ? "ready"
    : (!logo && logoAbsent) || (logo && failed === logo) || late === wait ? "absent" : "waiting";
  return <h1 className="cinema-title-name" aria-label={meta.name} data-logo={status}>
    {logo && <img key={logo} className="cinema-title-logo" src={logo} alt="" draggable={false} decoding="async" fetchPriority="high"
      onLoad={({ currentTarget: image }) => {
        if (image.naturalWidth < 8) { setFailed(logo); return; }
        void image.decode().then(() => { if (image.isConnected) setDecoded(logo); }).catch(() => {});
      }} onError={() => setFailed(logo)} />}
    <span className="cinema-title-text" aria-hidden="true">{meta.name}</span>
  </h1>;
}

function TitleMetadata({ meta, logoAbsent, home = false, people, children }: { meta: Meta; logoAbsent: boolean; home?: boolean; people?: ReactNode; children?: ReactNode }) {
  const series = meta.type === "series";
  const credits = (values: Meta["cast"], limit: number) => Array.isArray(values)
    ? values.map((person) => typeof person === "string" ? person : person?.name).filter(Boolean).slice(0, limit).join(", ")
    : typeof values === "string" ? values : "";
  // A series lists its cast only, and no running time: each episode shows its own.
  const director = series ? "" : credits(meta.director, 3);
  const cast = credits(meta.cast, 5);
  const facts = [meta.releaseInfo || meta.year, series ? undefined : runtimeText(meta.runtime),
    meta.imdbRating ? <span className="cinema-imdb-rating"><img src={imdbLogo} alt="IMDb" /> {meta.imdbRating}</span> : undefined,
    ...(Array.isArray(meta.genres) ? meta.genres : [])].filter(Boolean);
  return <article className={`cinema-title-info ${home ? "cinema-title-home" : "cinema-title-detail"}`} aria-label={meta.name}>
    <div className="cinema-title-copy">
      <TitleName meta={meta} logoAbsent={logoAbsent} />
      {/* On Home every line keeps its place, even empty, so a title with fewer details never moves the rows. */}
      {(home || facts.length > 0) && <ul className="cinema-title-facts">{facts.map((fact, index) => <li key={index}>{fact}</li>)}</ul>}
      {children}
      {(home || meta.description) && <p className="cinema-title-description">{meta.description}</p>}
      {people ?? ((home || director || cast) && <dl className="cinema-title-credits">
        {director && <div><dt>{c("Directed by")}</dt><dd>{director}</dd></div>}
        {cast && <div><dt>{c("Cast")}</dt><dd>{cast}</dd></div>}
      </dl>)}
    </div>
  </article>;
}

function Poster({ item, children, libraryImage }: { item: Meta | Video; children?: ReactNode; libraryImage?: ReactNode }) {
  const meta = "type" in item ? item : undefined;
  return <span className="cinema-poster">
    {libraryImage ?? <CinemaArt fallback={<strong>{meta ? meta.name : (item as Video).title}</strong>}
      sources={(pixels) => meta ? [stremioArtwork(meta.poster, "poster", pixels), safeMediaUrl(meta.poster)] : [safeMediaUrl((item as Video).thumbnail)]} />}
    {children}
  </span>;
}

type OpenCard = (item: CinemaItem, video?: Video) => void;
type CardProps = {
  item: CinemaItem; id: string; focused: boolean; saved: boolean; progress?: CinemaHistory;
  libraryProfile?: string; onOpen: OpenCard; onFocusId: (id: string) => void; onPreview?: (item: CinemaItem) => void;
};
/** A title's tile. Memoised, with stable callbacks: moving the selection re-renders the tile it leaves and
 *  the one it reaches, never every tile of every row (that cost a long task on each press while scrolling). */
const CinemaCard = memo(function CinemaCard({ item, id, focused, saved, progress, libraryProfile, onOpen, onFocusId, onPreview }: CardProps) {
  return <button type="button" className={actionClass(focused, "cinema-card")} data-cinema-focus={id} onFocus={() => onFocusId(id)}
    // A mouse that really moved: a row sliding under a pointer left where it was also sends this event, with no movement,
    // and the title shown above would then stop following the pad.
    onPointerMove={onPreview ? (event) => { if (event.pointerType === "mouse" && (event.movementX || event.movementY)) onPreview(item); } : undefined}
    aria-label={item.meta.type === "series" && progress && progress.videoTitle !== item.meta.name ? `${item.meta.name} · ${progress.videoTitle}` : item.meta.name}
    onClick={() => onOpen(item, progress ? { id: progress.videoId, title: progress.videoTitle } : undefined)}>
    <Poster item={item.meta} libraryImage={libraryProfile ? <CinemaLibraryPoster item={item} profile={libraryProfile} /> : undefined}>
      {saved && <span className="cinema-saved" aria-hidden="true">✓</span>}
      {progress && <progress aria-label={c("Continue watching")} value={progress.position} max={progress.duration} />}
      <span className="cover-gloss" aria-hidden="true" /><span className="cover-shine" aria-hidden="true" />
    </Poster>
  </button>;
});

/** One row of Home (or of search results). Memoised: a row the selection neither enters nor leaves isn't rendered again. */
const CinemaShelf = memo(function CinemaShelf({ title, subtitle, group, items, history = false, active, focusedId, rememberedId, savedIds, onOpen, onFocusId, onPreview, onMore, progressive }: {
  title: string; subtitle?: string; group: string; items: CinemaItem[]; history?: boolean; active: boolean;
  /** The focus when it is in this row, "" otherwise. */
  focusedId: string; savedIds: Set<string>; onOpen: OpenCard; onFocusId: (id: string) => void;
  rememberedId?: string;
  onPreview?: (item: CinemaItem) => void;
  progressive?: boolean;
  onMore?: (group: string) => void;
}) {
  const [limit, setLimit] = useState(() => {
    const rememberedIndex = rememberedId ? items.findIndex((item) => `${group}|${cinemaId(item)}` === rememberedId) : -1;
    return Math.max(24, rememberedIndex + 7);
  });
  const visibleCount = progressive ? Math.min(items.length, limit) : items.length;
  const requestMore = useCallback(() => {
    if (!active) return;
    if (visibleCount < items.length) setLimit(visibleCount + 24);
    if (visibleCount + 24 >= items.length) onMore?.(group);
  }, [active, visibleCount, items.length, onMore, group]);
  const hasMore = visibleCount < items.length || !!onMore;
  useEffect(() => {
    if (!active || !focusedId || !hasMore) return;
    if (items.slice(Math.max(0, visibleCount - 6), visibleCount).some((item) => focusedId === `${group}|${cinemaId(item)}`)) requestMore();
  }, [active, focusedId, group, items, visibleCount, hasMore, requestMore]);
  return <section className="cinema-shelf" data-cinema-home-rail={group}>
    <h2>{title}{subtitle && <small>{subtitle}</small>}</h2>
    <ShelfRail homeLayout className="cinema-rail" focusKey={focusedId} onNearEnd={hasMore ? requestMore : undefined}>{items.slice(0, visibleCount).map((item) => {
      const id = history ? `history:${cinemaId(item)}` : `${group}|${cinemaId(item)}`;
      return <CinemaCard key={id} item={item} id={id} focused={active && id === focusedId} saved={savedIds.has(cinemaId(item))}
        progress={history ? item as CinemaHistory : undefined} onOpen={onOpen} onFocusId={onFocusId} onPreview={onPreview} />;
    })}</ShelfRail>
  </section>;
});

// App keeps this tab mounted once opened (keepAlive), so coming back never rebuilds or re-lays it out.
export function StreamingTab({ active, setHomeWaiting }: { active: boolean; setHomeWaiting: (waiting: boolean) => void }) {
  const profile = useServiceLinks(state => state.stremioProfile);
  const [statusFailed, setStatusFailed] = useState(false);
  const statusRequested = useRef(false);
  useEffect(() => {
    if (!active || statusRequested.current) return;
    statusRequested.current = true;
    setStatusFailed(false);
    void stremioStatus().catch(() => {
      statusRequested.current = false;
      setStatusFailed(true);
    });
  }, [active]);
  useLayoutEffect(() => { if (!profile) setHomeWaiting(!statusFailed); }, [profile, statusFailed, setHomeWaiting]);
  if (!profile) return statusFailed ? <main className="aster-tab-page">
    <p className="aster-panel-copy" role="alert">{c("Could not load this catalog")}</p>
  </main> : null;
  return <StreamingProfile key={profile} active={active} profile={profile} setHomeWaiting={setHomeWaiting} />;
}

function StreamingProfile({ active, profile, setHomeWaiting }: { active: boolean; profile: string; setHomeWaiting: (waiting: boolean) => void }) {
  const configured = useStore((s) => s.settings?.aster?.streamingAddons) ?? defaultAddons;
  const downloadFolder = useStore((s) => s.settings?.aster?.cinemaDownloadFolder);
  const downloadSort = useStore((s) => s.settings?.aster?.cinemaDownloadSort ?? "date");
  const libraryType = useStore((s) => {
    const saved = s.settings?.aster?.cinemaLibraryType;
    return saved === "movie" || saved === "series" ? saved : "all";
  });
  const librarySort = useStore((s) => s.settings?.aster?.cinemaLibrarySort) ?? "recent";
  const savedSeek = useStore((s) => s.settings?.aster?.cinemaSeekSeconds) ?? 15;
  const seekSeconds = cinemaSeekIntervals.includes(savedSeek) ? savedSeek : 15;
  const savedShoulderSeek = useStore((s) => s.settings?.aster?.cinemaShoulderSeekSeconds) ?? 30;
  const shoulderSeekSeconds = cinemaShoulderSeekIntervals.includes(savedShoulderSeek) ? savedShoulderSeek : 30;
  const [addons, setAddons] = useState<Addon[]>([]);
  const [addonsReady, setAddonsReady] = useState(false);
  const [account, setAccount] = useState<CinemaAccountEntry[]>(() => {
    adoptLegacyCinemaLibrary(profile);
    return readCinemaAccount(profile);
  });
  const linked = profile !== "guest";
  const [libraryGrid] = useState(() => {
    const element = document.createElement("div");
    element.className = "cinema-grid";
    return element;
  });
  const libraryMount = useRef<HTMLDivElement>(null);
  const libraryScroll = useRef(0);
  const returningLibraryFocus = useRef<string | undefined>(undefined);
  const returningHomeFocus = useRef(false);
  const visitedLibrary = useRef(false);
  const [section, setSection] = useState<Section>(!linked && useServiceLinks.getState().cinemaOffline ? "downloads" : "home");
  const sectionRef = useRef(section);
  sectionRef.current = section;
  const [route, setRoute] = useState<Detail | null>(null);
  const [focused, setFocused] = useState("");
  const [opened, setOpened] = useState<{ item: CinemaItem; logoAbsent: boolean } | null>(null);
  const current = opened?.item ?? null;
  const [sectionMenu, setSectionMenu] = useState(false);
  const [extrasPopup, setExtrasPopup] = useState<"reviews" | "saga">();
  // The person whose films and series are open over the title's page.
  const [personPopup, setPersonPopup] = useState<CreditedPerson>();
  const collectionFocus = useRef<{ scene: string; origin: string; restored?: boolean } | undefined>(undefined);
  const personParts = usePersonTitles(personPopup, current?.meta.id);
  const backdropTrailers = useStore((s) => s.settings?.aster?.cinemaBackdropTrailers) !== false;
  const [kind, setKind] = useState("movie");
  const [discoveryShelf, setDiscoveryShelf] = useState("");
  const [genre, setGenre] = useState("");
  const [discovered, setDiscovered] = useState<Discovery | null>(null);
  const [discoveryLoading, setDiscoveryLoading] = useState<string>();
  const discoverEnd = useRef<HTMLDivElement>(null);
  const pendingPages = useRef(new Set<string>());
  const retryShelfAfter = useRef(new Map<string, number>());
  const [homeResults, setHomeResults] = useState(() => warmHome(configured));
  const [hero, setHero] = useState<Hero>();
  const [hoveredHomeItem, setHoveredHomeItem] = useState<CinemaItem>();
  const [homeLimit, setHomeLimit] = useState(homeBatchSize * 2);
  const homeEnd = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState("");
  const [searchText, setSearchText] = useState("");
  const [searchTyping, setSearchTyping] = useState(false);
  const [searchAttempt, setSearchAttempt] = useState(0);
  const [searchStatus, setSearchStatus] = useState<"idle" | "loading" | "failed">("idle");
  const searchField = useRef<HTMLInputElement>(null);
  const [direction, setDirection] = useState<string>();
  const [searchResults, setSearchResults] = useState<CinemaItem[]>([]);
  const [library, setLibrary] = useState(() => readCinemaLibrary(profile));
  const [history, setHistory] = useState(() => readCinemaHistory(profile));
  const [watched, setWatched] = useState(() => readCinemaWatched(profile));
  const seasonTabsId = useId();
  const seasonPanelId = `${seasonTabsId}-panel`;
  const [season, setSeason] = useState<EpisodeSeason>();
  const [selectedEpisode, setEpisode] = useState<Video | null>(null);
  const [sourceResult, setSourceResult] = useState<SourceResult>();
  const sourceRequest = useRef<string | undefined>(undefined);
  const [provider, setProvider] = useState("");
  const [playing, setPlaying] = useState<CinemaPlaying | null>(null);
  const playbackTorrent = useRef<Stream | undefined>(undefined);
  const [playerBack, setPlayerBack] = useState<Detail | null>("detail");
  const [jobs, setJobs] = useState<CinemaDownload[]>([]);
  const [jobsError, setJobsError] = useState<boolean>();
  const [downloadSeries, setDownloadSeries] = useState<string>();
  const [downloadSeason, setDownloadSeason] = useState<number>();
  const [deleteDirect, setDeleteDirect] = useState(false);
  const [downloadAction, setDownloadAction] = useState<CinemaDownload | null>(null);
  const [folderPicker, setFolderPicker] = useState<"download" | "manage" | null>(null);
  const [pending, setPending] = useState<CinemaDownloadRequest | null>(null);
  const pendingActivityOrigin = useRef<ActivityOrigin>(undefined);
  const flightDownloads = useRef(new Set<string>());
  const [movingDownloads, setMovingDownloads] = useState(false);
  const savingDestination = useRef(false);
  const [torrentLoading, setTorrentLoading] = useState<{
    title: string; artwork?: CinemaArtwork; job?: CinemaDownload; error?: string; source: Stream;
  } | null>(null);
  const transient = useRef<TransientTask | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const request = useRef(0);
  const viewport = useRef<HTMLDivElement>(null);
  const remembered = useRef<Record<string, string>>({});
  const episodeFocus = useRef(new Map<EpisodeSeason, string>());
  const restoringDetailFocus = useRef<string | undefined>(undefined);
  const detailScroll = useRef<Record<string, number>>({});
  const homeAlignment = useRef<{ box: HTMLElement; rail: HTMLElement; contentTop: number } | undefined>(undefined);
  const firstEpisodeOnScreen = useRef<string | undefined>(undefined);
  /** A season was just picked: its episode takes the focus without moving a page that already shows it. */
  const switchingSeason = useRef(false);
  const homeRailFocus = useRef(new Map<string, string>());
  const lastProgress = useRef<{ position: number; duration: number } | null>(null);
  const scene = route === "detail" && current ? `detail:${cinemaId(current)}`
    : route === "sources" && current ? `sources:${cinemaId(current)}:${selectedEpisode?.id ?? ""}` : route ??
    (section === "downloads" && downloadSeries ? `downloads:${downloadSeries}` : section);
  const modal = !!(searchTyping || sectionMenu || extrasPopup || personPopup || folderPicker || downloadAction || torrentLoading);

  useEffect(() => {
    let live = true;
    const read = (urls: string[]) => Promise.allSettled(urls.map(async (url) => ({ url, manifest: await getManifest(url) })))
      .then((results) => results.flatMap((result) => result.status === "fulfilled" ? [result.value] : []));
    const locals = read([...new Set([CINEMETA, ...configured])]);
    const remote = stremioAddons().then((items) => read(items.map((item) => item.id))).catch(() => []);
    void locals.then((items) => {
      if (!live) return;
      setAddons(items);
      setAddonsReady(true);
    });
    void Promise.all([remote, locals]).then(([synced, local]) => {
      if (!live) return;
      const official = local.find(({ url }) => url === CINEMETA);
      const remoteAddons = synced.map((item) => item.manifest.id === cinemetaManifestId && official ? official : item);
      setAddons([...remoteAddons, ...local.filter((item) => !remoteAddons.some((entry) => entry.manifest.id === item.manifest.id))]);
    });
    if (linked) void cinemaAccountLibrary().then((entries) => { if (live) { setAccount(entries); saveCinemaAccount(profile, entries); } }).catch(() => {});
    return () => { live = false; };
  }, [configured, linked, profile]);

  const shelves = useMemo(() => addons.flatMap((addon) => (addon.manifest.catalogs ?? [])
    .filter((catalog) => ["movie", "series"].includes(catalog.type)).map((catalog) => ({ addon, catalog }))), [addons]);
  // Memoised: the page renders on every move of the selection, the add-ons' catalogs change rarely.
  const officialCatalogs = useMemo(() => featuredCatalogs.flatMap(([type, id]) => {
    const shelf = shelves.find(({ addon, catalog }) => addon.manifest.id === cinemetaManifestId && catalog.type === type && catalog.id === id);
    return shelf ? [shelf] : [];
  }), [shelves]);
  const discoverable = useMemo(() => [...officialCatalogs, ...shelves.filter((shelf) => !officialCatalogs.includes(shelf))]
    .filter(({ catalog }) => catalog.type === kind &&
      !catalog.extra?.some(({ name, isRequired }) => isRequired && name !== catalogFacet(catalog)?.name)), [officialCatalogs, shelves, kind]);
  const selectedShelf = discoverable.find((shelf) => shelfId(shelf) === discoveryShelf) ?? discoverable[0];
  const discoverYear = selectedShelf?.addon.manifest.id === cinemetaManifestId && selectedShelf.catalog.id === "year";
  const facet = selectedShelf && catalogFacet(selectedShelf.catalog);
  const genres = facet?.options;
  const genreRequired = facet?.required;
  const currentGenre = genre && genres?.includes(genre) ? genre : genreRequired ? genres?.[0] ?? "" : "";
  const discoverKey = selectedShelf && JSON.stringify([shelfResourceId(selectedShelf), facet?.name, currentGenre]);
  const discoverSelection = useRef(discoverKey);
  discoverSelection.current = discoverKey;

  // Andrea, 14 Dec: the rows follow the order and the switches of Settings → Stremio → «Manage sections».
  const sectionOrder = useStore((s) => s.settings?.aster?.cinemaSectionOrder);
  const hiddenSections = useStore((s) => s.settings?.aster?.cinemaHiddenSections);
  const everyShelf = useMemo(() => homeShelves(addons), [addons]);
  useEffect(() => {
    if (addonsReady) publishCinemaSections(everyShelf.map((shelf) => ({ id: shelfId(shelf), label: catalogLabel(shelf) })));
  }, [addonsReady, everyShelf]);
  const homePlan = useMemo(() => arrangeCinemaSections(everyShelf, shelfId, sectionOrder, hiddenSections),
    [everyShelf, sectionOrder, hiddenSections]);
  const currentHomePlan = useRef(homePlan);
  const homeRequested = useRef(new Set<string>());
  // Requests of a plan that is no longer current don't count for the new one.
  if (currentHomePlan.current !== homePlan) homeRequested.current = new Set();
  currentHomePlan.current = homePlan;
  const homeByKey = useMemo(() => new Map(homeResults.map((row) => [shelfResourceId(row.shelf), row])), [homeResults]);
  const homePage = useMemo(() => homePlan.slice(0, homeLimit), [homePlan, homeLimit]);
  const shelvesContent = useMemo(() => addonsReady ? homePage.flatMap((shelf) => {
    const row = homeByKey.get(shelfResourceId(shelf));
    return row?.items.length ? [row] : [];
  }) : homeResults.filter((row) => row.items.length), [addonsReady, homeByKey, homePage, homeResults]);
  const boardReady = addonsReady && homePage.every((shelf) => homeByKey.has(shelfResourceId(shelf)));
  const boardWaiting = !route && section === "home" && !shelvesContent.length && !boardReady;
  useLayoutEffect(() => { setHomeWaiting(boardWaiting); }, [boardWaiting, setHomeWaiting]);

  useEffect(() => {
    // Prepared ahead of its first opening (App's useWarmTabs) the tab reads its first shelves; the rest waits for it to be shown.
    if ((!active && homeResults.length > 0) || route || section !== "home" || !addonsReady) return;
    const batch = homePage.filter((shelf) => !homeByKey.has(shelfResourceId(shelf))).slice(0, homeBatchSize * 2);
    if (!batch.length) return;
    // Each row is shown as its own answer arrives: a slow add-on no longer holds the others back.
    // A row's arrival re-runs this effect, so a row is asked for once and its answer is kept
    // as long as the plan it belongs to is still the current one.
    const plan = homePlan;
    const requested = homeRequested.current;
    for (const shelf of batch) {
      const id = shelfResourceId(shelf);
      if (requested.has(id)) continue;
      requested.add(id);
      void getCatalogPage(shelf.addon.url, shelf.catalog, 0, shelf.facet)
        .catch(() => ({ items: [], nextOffset: null }))
        .then((page) => {
          requested.delete(id);
          if (currentHomePlan.current !== plan) return;
          setHomeResults((previous) =>
            previous.some((row) => shelfResourceId(row.shelf) === id) ? previous : [...previous, appendCatalogPage(shelf, page)]);
        });
    }
  }, [active, route, section, addonsReady, homePage, homeByKey, homePlan]);

  useEffect(() => {
    if (!active || route || section !== "home" || !boardReady || homeLimit >= homePlan.length) return;
    const marker = homeEnd.current;
    if (!marker || !viewport.current) return;
    let live = true;
    const observer = new IntersectionObserver((entries) => {
      if (!live || !entries.some((entry) => entry.isIntersecting)) return;
      observer.disconnect();
      setHomeLimit((previous) => Math.min(previous + homeBatchSize, homePlan.length));
    }, { root: viewport.current, rootMargin: "0px 0px 40% 0px" });
    observer.observe(marker);
    return () => { live = false; observer.disconnect(); };
  }, [active, route, section, boardReady, homeLimit, homePlan.length]);

  useEffect(() => {
    const exact = new Set(homePlan.map(shelfResourceId));
    if (addonsReady) setHomeResults((previous) => {
      const retained = previous.filter(({ shelf }) => exact.has(shelfResourceId(shelf)));
      return retained.length === previous.length ? previous : retained;
    });
  }, [addonsReady, homePlan]);

  const homePaging = useRef({ active, route, section, shelvesContent });
  homePaging.current = { active, route, section, shelvesContent };
  const loadMoreShelf = useCallback((group: string) => {
    const scope = homePaging.current;
    if (!scope.active || scope.route || scope.section !== "home") return;
    const row = scope.shelvesContent.find(({ shelf }) => shelfId(shelf) === group);
    if (!row || row.nextOffset === null) return;
    const key = shelfResourceId(row.shelf);
    if (pendingPages.current.has(key) || (retryShelfAfter.current.get(key) ?? 0) > Date.now()) return;
    pendingPages.current.add(key);
    const { shelf } = row;
    void getCatalogPage(shelf.addon.url, shelf.catalog, row.nextOffset, shelf.facet).then((page) => {
      retryShelfAfter.current.delete(key);
      setHomeResults((previous) => previous.map((entry) => entry === row ? appendCatalogPage(shelf, page, row.items) : entry));
    }).catch(() => {
      retryShelfAfter.current.set(key, Date.now() + 4000);
    }).finally(() => pendingPages.current.delete(key));
  }, []);

  const activeDiscovery = discovered?.key === discoverKey ? discovered : null;
  const loadDiscovery = useCallback((retry = false) => {
    if (!active || route || section !== "discover" || !discoverKey || !selectedShelf || (genreRequired && !currentGenre)) return;
    if (activeDiscovery && (activeDiscovery.nextOffset === null || (activeDiscovery.failed && !retry))) return;
    const offset = activeDiscovery?.nextOffset ?? 0;
    const initial = activeDiscovery?.items ?? [];
    const request = JSON.stringify([discoverKey, offset]);
    if (pendingPages.current.has(request)) return;
    pendingPages.current.add(request);
    setDiscoveryLoading(request);
    const contentFacet = currentGenre && facet ? { name: facet.name, value: currentGenre } : undefined;
    void getCatalogPage(selectedShelf.addon.url, selectedShelf.catalog, offset, contentFacet).then((page) => {
      if (discoverSelection.current === discoverKey) setDiscovered({ key: discoverKey, ...appendCatalogPage(selectedShelf, page, initial) });
    }).catch(() => {
      if (discoverSelection.current === discoverKey) setDiscovered({ key: discoverKey, shelf: selectedShelf, items: initial, nextOffset: offset, failed: true });
    }).finally(() => {
      pendingPages.current.delete(request);
      setDiscoveryLoading((current) => current === request ? undefined : current);
    });
  }, [active, route, section, discoverKey, selectedShelf, genreRequired, currentGenre, facet?.name, activeDiscovery]);

  useEffect(() => {
    if (!activeDiscovery) loadDiscovery();
  }, [activeDiscovery, loadDiscovery]);

  useEffect(() => {
    const marker = discoverEnd.current;
    const box = viewport.current;
    if (!active || route || section !== "discover" || !marker || !box || !activeDiscovery || activeDiscovery.failed) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) loadDiscovery();
    }, { root: box, rootMargin: "0px 0px 70% 0px" });
    observer.observe(marker);
    return () => observer.disconnect();
  }, [active, route, section, activeDiscovery, loadDiscovery]);

  useEffect(() => {
    if (!active || section !== "downloads" || !cinemaDownloadsAvailable) return;
    let live = true;
    const refresh = () => void cinemaDownloadJobs().then((items) => {
      if (live) { setJobs(items.filter((job) => !job.transient)); setJobsError(false); }
    }, () => { if (live) setJobsError(true); });
    refresh();
    const timer = window.setInterval(refresh, 1200);
    return () => { live = false; window.clearInterval(timer); };
  }, [active, section]);
  const saved = useMemo(() => distinct([...library, ...account.filter((item) => item.saved).map((item) => ({ meta: item }))]), [library, account]);
  const savedIds = useMemo(() => new Set(saved.map(cinemaId)), [saved]);
  const savedItems = useMemo(() => {
    const result = saved.filter((item) => libraryType === "all" || item.meta.type === libraryType);
    if (librarySort === "title") result.sort((a, b) => a.meta.name.localeCompare(b.meta.name, language()));
    if (librarySort === "last-watched" || librarySort === "most-watched") {
      const remote = new Map(account.map((item) => [cinemaId({ meta: item }), item]));
      const local = new Map(watched.map((item) => [item.id, item]));
      const resume = new Map(history.map((item) => [cinemaId(item), item.updated]));
      const sortValue = (item: CinemaItem) => {
        const id = cinemaId(item);
        if (librarySort === "most-watched") return Math.max(remote.get(id)?.timesWatched ?? 0, local.get(id)?.sessions ?? 0);
        const remoteDate = Date.parse(remote.get(id)?.lastWatched ?? "");
        return Math.max(local.get(id)?.updated ?? 0, resume.get(id) ?? 0, Number.isFinite(remoteDate) ? remoteDate : 0);
      };
      result.sort((a, b) => sortValue(b) - sortValue(a));
    }
    return result;
  }, [saved, librarySort, libraryType, account, watched, history]);
  // Memoised: the Continue watching row keeps the same titles (and doesn't re-render) while the focus moves.
  const viewing = useMemo(() => distinct([...history, ...account.flatMap((item) => {
    if (!item.videoId || !item.position || !item.duration || item.position >= item.duration - 5) return [];
    return [{ meta: item, videoId: item.videoId, videoTitle: item.name, position: item.position, duration: item.duration, updated: 0 } satisfies CinemaHistory];
  })]) as CinemaHistory[], [history, account]);
  const playingId = (meta: Meta, video?: Video | null) => video?.id ?? meta.id;
  const remoteItem = ({ meta }: CinemaItem) => ({ id: meta.id, type: meta.type, name: meta.name, poster: meta.poster });
  const isSaved = (item: CinemaItem) => savedIds.has(cinemaId(item));

  const saveItem = (item: CinemaItem) => {
    const id = cinemaId(item);
    const value = !isSaved(item);
    setLibrary((previous) => {
      const next = value ? distinct([item, ...previous]).slice(0, 500) : previous.filter((entry) => cinemaId(entry) !== id);
      saveCinemaLibrary(profile, next);
      return next;
    });
    if (!linked) return;
    setAccount((previous) => {
      const existing = previous.find((entry) => cinemaId({ meta: entry }) === id);
      return [{ ...remoteItem(item), ...existing, saved: value }, ...previous.filter((entry) => cinemaId({ meta: entry }) !== id)];
    });
    void cinemaAccountLibrarySet(remoteItem(item), value).catch(() => toast(t("Could not save settings"), "warn", "stremio"));
  };
  const removeHistory = (item: CinemaItem) => {
    const id = cinemaId(item);
    setHistory((previous) => {
      const next = previous.filter((entry) => cinemaId(entry) !== id);
      saveCinemaHistory(profile, next);
      return next;
    });
    setAccount((previous) => previous.map((entry) => cinemaId({ meta: entry }) === id ? { ...entry, position: 0, duration: 0 } : entry));
    if (linked) void cinemaAccountProgress(remoteItem(item), 0, 0).catch(() => toast(t("Could not save settings"), "warn", "stremio"));
  };
  const historySaved = useRef(0);
  const record = (data: CinemaPlaying, position: number, duration: number, send = false) => {
    if (!current || (playerBack !== "detail" && playerBack !== "sources") || position < 1 || !Number.isFinite(position) || !Number.isFinite(duration) || duration < 1) return;
    const id = cinemaId(current);
    if (!lastProgress.current) {
      setWatched((previous) => {
        const sessions = (previous.find((item) => item.id === id)?.sessions ?? 0) + 1;
        const next = [{ id, updated: Date.now(), sessions }, ...previous.filter((item) => item.id !== id)].slice(0, 500);
        saveCinemaWatched(profile, next);
        return next;
      });
    }
    lastProgress.current = { position, duration };
    const complete = position >= duration - 5;
    const videoTitle = current.meta.type === "series" ? episode?.title || data.name : current.meta.name;
    const entry = { ...current, videoId: data.id, videoTitle, position, duration, updated: Date.now() };
    setHistory((previous) => {
      const rest = previous.filter((item) => cinemaId(item) !== id);
      const next = complete ? rest : [entry, ...rest].slice(0, 70);
      // The whole list is rewritten to disk at pauses, at the end and every fifteen seconds,
      // not at every tick of the clock: that write runs on the same thread as the picture.
      const due = Date.now() - historySaved.current >= 15_000;
      if (send || complete || due) {
        historySaved.current = Date.now();
        saveCinemaHistory(profile, next);
      }
      return next;
    });
    if (send && linked) {
      setAccount((previous) => previous.map((item) => cinemaId({ meta: item }) === id ? {
        ...item, videoId: complete ? undefined : data.id, position: complete ? 0 : position, duration: complete ? 0 : duration,
      } : item));
      void cinemaAccountProgress(remoteItem(current), complete ? 0 : position, complete ? 0 : duration, complete ? undefined : data.id).catch(() => {});
    }
  };

  function work<T>(promise: Promise<T>, apply: (result: T) => void) {
    const id = ++request.current;
    setFailure("");
    setBusy(true);
    void promise.then((result) => { if (id === request.current) apply(result); },
      () => { if (id === request.current) setFailure(t("Could not load the content")); })
      .finally(() => { if (id === request.current) setBusy(false); });
  }
  const go = (next: Detail | null) => {
    collectionFocus.current = undefined;
    request.current++;
    setHoveredHomeItem(undefined);
    setExtrasPopup(undefined);
    setPersonPopup(undefined);
    setRoute(next);
    setDirection(undefined);
    setBusy(false);
    setFailure("");
  };
  const changeSection = (next: Section) => {
    if (next === section && !route) return "edge" as const;
    go(null);
    setSection(next);
  };
  // The download pill in the top bar lands on the Downloads page, whatever was open here.
  const openDownloads = useCinemaDownloadActivity((s) => s.openDownloads);
  useEffect(() => {
    if (!openDownloads) return;
    useCinemaDownloadActivity.setState({ openDownloads: 0 });
    go(null);
    setSection("downloads");
  }, [openDownloads]);
  const changeKind = (next: string) => {
    setKind(next);
    setDiscoveryShelf("");
    setGenre("");
  };
  const nextSection = (step: number) => {
    const next = sections[sections.indexOf(section) + step];
    return next ? changeSection(next) : "edge";
  };
  const defaultMetaOrigin = addons.find(({ manifest }) => manifest.id === "com.linvo.cinemeta")?.url ?? CINEMETA;
  const openItem = (item: CinemaItem, video?: Video) => {
    if (!route && section === "library") {
      libraryScroll.current = viewport.current?.scrollTop ?? 0;
      remembered.current.library = `saved|${cinemaId(item)}`;
    }
    const origin = item.addon ?? defaultMetaOrigin;
    const resolveTitle = ({ meta, logoAbsent }: TitleMetadataResult) => ({ logoAbsent, item: { ...item,
      meta: { ...meta, background: safeMediaUrl(meta.background) ?? item.meta.background,
        poster: safeMediaUrl(meta.poster) ?? item.meta.poster },
    } });
    const cached = cachedTitleMetadata(origin, item.meta);
    setOpened(cached ? resolveTitle(cached) : { item, logoAbsent: false });
    const initialEpisode = item.meta.type === "series" ? video : undefined;
    setSeason(initialEpisode?.season === undefined ? undefined : seasonOf(initialEpisode));
    setEpisode(initialEpisode ?? null);
    episodeFocus.current.clear();
    remembered.current[`detail:${cinemaId(item)}`] = "";
    firstEpisodeOnScreen.current = undefined;
    switchingSeason.current = false;
    restoringDetailFocus.current = item.meta.type === "series" ? "opening-episode" : undefined;
    setProvider("");
    go("detail");
    if (!cached) work(getTitleMetadata(origin, item.meta), (details) => setOpened(resolveTitle(details)));
  };
  /** A: an episode's own page of playback sources. The list's scroll is kept for B. */
  const selectEpisode = (video: Video) => {
    if (route === "detail" && current) detailScroll.current[`detail:${cinemaId(current)}`] = viewport.current?.scrollTop ?? 0;
    setSeason(seasonOf(video));
    setEpisode(video);
    setProvider("");
    setFailure("");
    go("sources");
  };
  const selectSeason = (number: EpisodeSeason) => {
    if (number === activeSeason) return;
    setSeason(number);
    setEpisode(null);
    // A season always opens the same way: its first episode selected, and the page at the one place
    // that shows the season row with the list starting right under it.
    restoringDetailFocus.current = "season-first";
    switchingSeason.current = true;
    setProvider("");
    setFailure("");
  };
  const performSearch = (value: string) => {
    const text = value.trim();
    setSearchTyping(false);
    searchField.current?.blur();
    if (text === query && searchStatus !== "failed") return;
    setQuery(text);
    setSearchText(text);
    setSearchResults([]);
    setSearchStatus(text ? "loading" : "idle");
    setSearchAttempt((previous) => previous + 1);
    remembered.current.search = "search";
    setFocused("search");
  };
  useEffect(() => {
    if (!active || route || section !== "search" || !query || !addonsReady) return;
    let live = true;
    const candidates = shelves.filter(({ catalog }) => catalog.extra?.some(({ name }) => name === "search")).slice(0, 18);
    void Promise.allSettled(candidates.map(async (shelf) => mediaItems(await getCatalog(shelf.addon.url, shelf.catalog, query), shelf))).then((results) => {
      if (!live) return;
      const titles = results.flatMap((result) => result.status === "fulfilled" ? result.value : []);
      setSearchResults(rankSearchResults(titles, query));
      setSearchStatus(results.length && results.every((result) => result.status === "rejected") ? "failed" : "idle");
    });
    return () => { live = false; };
  }, [active, addonsReady, query, route, searchAttempt, section, shelves]);

  const startPlayer = (data: CinemaPlaying, from: Detail | null, selectedTorrent?: Stream) => {
    setPlayerBack(from);
    setPlaying(data);
    playbackTorrent.current = selectedTorrent;
    lastProgress.current = null;
    go("player");
  };
  const resumeAt = (id: string) => viewing.find((item) =>
    current && cinemaId(item) === cinemaId(current) && item.videoId === id)?.position ?? resumeTime(id);
  const pickStream = (stream: Stream) => {
    if (!current) return;
    const id = playingId(current.meta, episode);
    const title = current.meta.type === "series" ? episode?.title || current.meta.name : current.meta.name;
    const url = safeMediaUrl(stream.url);
    const external = safeMediaUrl(stream.externalUrl);
    if (url || (stream.ytId && /^[\w-]{11}$/.test(stream.ytId))) {
      startPlayer({ id, name: title, url: url ?? "", at: resumeAt(id), artwork: current.meta, source: "direct",
        durationHint: runtimeSeconds(current.meta.type === "series" ? episode?.runtime : current.meta.runtime),
        subtitles: [...(Array.isArray(stream.subtitles) ? stream.subtitles : []), ...subtitles], youtube: url ? undefined : stream.ytId }, route === "sources" ? "sources" : "detail");
    } else if (external) void api.openUrl(external);
    else playTorrent(stream);
  };
  const closePlayer = () => {
    const progress = lastProgress.current;
    if (playing && progress) record(playing, progress.position, progress.duration, true);
    if (current?.meta.type === "series" && playerBack === "detail") {
      restoringDetailFocus.current = remembered.current[`detail:${cinemaId(current)}`] || (episode ? `episode:${episode.id}` : "save");
    }
    go(playerBack);
    setPlaying(null);
    closeTransient();
  };
  const torrent = (stream: Stream) => {
    if (stream.infoHash && /^[a-f0-9]{40}$/i.test(stream.infoHash)) return { infoHash: stream.infoHash };
    if (stream.url && /^magnet:\?xt=urn:btih:(?:[a-f0-9]{40}|[a-z2-7]{32})(?:&|$)/i.test(stream.url)) return { magnet: stream.url };
    return null;
  };
  const supportedTorrent = (stream: Stream) => cinemaDownloadsAvailable && !!torrent(stream);
  const opensInPlayer = (stream: Stream) => !!safeMediaUrl(stream.url)
    || !!(stream.ytId && /^[\w-]{11}$/.test(stream.ytId))
    || (!safeMediaUrl(stream.externalUrl) && supportedTorrent(stream));
  const isPlayable = (stream: Stream) => opensInPlayer(stream) || !!safeMediaUrl(stream.externalUrl);
  const torrentRequest = (stream: Stream) => {
    const data = torrent(stream);
    if (!current || !data) return null;
    return {
      ...data, title: current.meta.type === "series" && episode?.title && episode.title !== current.meta.name
        ? `${current.meta.name} · ${episode.title}` : current.meta.name,
      fileIdx: stream.fileIdx, trackers: Array.isArray(stream.sources) ? stream.sources.filter((source) => typeof source === "string").map((source) => source.replace(/^tracker:/, "")) : undefined,
      mediaId: current.meta.id, videoId: playingId(current.meta, episode),
      // The engine saves these pictures for offline use: the largest public sizes, not the catalog's thumbnails.
      media: { type: current.meta.type, title: current.meta.name, poster: stremioArtwork(current.meta.poster, "poster", 780) ?? current.meta.poster,
        background: stremioArtwork(current.meta.background, "background", 1920) ?? current.meta.background,
        logo: current.meta.logo, releaseInfo: current.meta.releaseInfo || current.meta.year?.toString(), season: episode?.season,
        episode: episode && episodeNumber(episode), episodeTitle: episode?.title, thumbnail: episode?.thumbnail },
    };
  };
  const queue = (data: CinemaDownloadRequest, folder: string, origin?: ActivityOrigin) => {
    void addCinemaDownload({ ...data, folder }).then((job) => {
      if (origin && job.status === "queued" && !flightDownloads.current.has(job.id) && !jobs.some((entry) => entry.id === job.id)) {
        flightDownloads.current.add(job.id);
        rememberActivityOrigin(`stremio:${job.id}`, origin);
      }
      setJobs((previous) => [...previous.filter((entry) => entry.id !== job.id), job]);
      toast(c("Download queued"), "info", "stremio");
    }).catch(() => toast(c("Download error"), "warn", "stremio"));
  };
  function closeTransient(task = transient.current) {
    if (!task || task.cancelled) return;
    task.cancelled = true;
    window.clearTimeout(task.timer);
    window.clearTimeout(task.deadline);
    // The next attempt waits for this job to be removed, including a pending request.
    transientCleanup = task.request.then(async (job) => {
      await actCinemaDownload(job.id, "remove");
    }).catch(() => {});
    if (transient.current === task) transient.current = null;
  }
  useEffect(() => () => closeTransient(), []);
  // The tab stays mounted while another one is on screen: playback never goes on out of sight.
  const tabShown = useStore((s) => s.view === "streaming");
  const closeOnLeave = useRef<() => void>(undefined);
  closeOnLeave.current = () => {
    setExtrasPopup(undefined);
    setPersonPopup(undefined);
    if (route === "player") closePlayer();
    if (torrentLoading) { closeTransient(); setTorrentLoading(null); }
  };
  useEffect(() => { if (!tabShown) closeOnLeave.current?.(); }, [tabShown]);

  function playTorrent(stream: Stream) {
    const data = torrentRequest(stream);
    if (!current || !data || !cinemaDownloadsAvailable || transient.current) return;
    const item = current;
    const back: Detail = route === "sources" ? "sources" : "detail";
    const request = transientCleanup.then(() => {
      if (task.cancelled) throw new Error("Stream selection cancelled");
      return addCinemaDownload({ ...data, transient: true });
    });
    const task: TransientTask = { cancelled: false, request };
    transient.current = task;
    const pending = { title: data.title, artwork: item.meta, source: stream };
    const preferConversion = /\b(?:[hx][ .-]?265|hevc)\b/i.test([stream.name, stream.title, stream.description].join(" "));
    const durationHint = runtimeSeconds(item.meta.type === "series" ? episode?.runtime : item.meta.runtime);
    setTorrentLoading(pending);
    const fail = (reason: "timeout" | "transfer" | "unavailable") => {
      if (task.cancelled) return;
      api.log("warn", `Cinema torrent start ${reason}`);
      setTorrentLoading({ ...pending, error: c(reason === "timeout" ? "The torrent did not start in time" : "The torrent source could not be read") });
      closeTransient(task);
    };
    task.deadline = window.setTimeout(() => fail("timeout"), 90_000);
    const watch = (job: CinemaDownload) => {
      if (task.cancelled) return;
      if (job.status === "error") { fail("transfer"); return; }
      const url = job.streamable || job.status === "complete" ? cinemaTorrentMediaUrl(job.id) : null;
      if (url) {
        window.clearTimeout(task.deadline);
        const at = viewing.find((entry) => cinemaId(entry) === cinemaId(item) && entry.videoId === data.videoId)?.position ?? resumeTime(data.videoId);
        setTorrentLoading(null);
        startPlayer({ id: data.videoId, name: data.title, url, at, artwork: item.meta, source: "torrent", torrentJobId: job.id, openingSample: job,
          preferConversion, durationHint,
          subtitles: [...(Array.isArray(stream.subtitles) ? stream.subtitles : []), ...subtitles] }, back, stream);
        return;
      }
      setTorrentLoading({ ...pending, job });
      task.timer = window.setTimeout(() => {
        if (task.cancelled) return;
        void cinemaDownloadTelemetry(job.id).then((next) => {
          // Both active and completed torrent files are validated by the native media URL.
          if (next) watch(next);
          else fail("unavailable");
        }, () => fail("unavailable"));
      }, 850);
    };
    void request.then(watch, () => fail("unavailable"));
  }

  function download(stream: Stream, origin: ActivityOrigin | undefined) {
    if (!cinemaDownloadsAvailable || savingDestination.current) return;
    const data = torrentRequest(stream);
    if (!data) return;
    if (downloadFolder) queue(data, downloadFolder, origin);
    else { pendingActivityOrigin.current = origin; setPending(data); setFolderPicker("download"); }
  }
  const jobAction = async (id: string, action: "pause" | "resume" | "delete") => {
    await actCinemaDownload(id, action);
    if (action === "delete") setJobs((items) => items.filter((item) => item.id !== id));
    const items = await cinemaDownloadJobs().catch(() => undefined);
    if (items) setJobs(items.filter((item) => !item.transient));
  };
  const episodeList = useMemo(() => {
    if (current?.meta.type !== "series" || !Array.isArray(current.meta.videos)) return [];
    const unique = new Map<string, Video>();
    for (const video of current.meta.videos) {
      if (typeof video?.id === "string" && video.id.trim() && !unique.has(video.id)) unique.set(video.id, video);
    }
    const sortOrder = (number: EpisodeSeason) => number === null ? Infinity : number === 0 ? Number.MAX_SAFE_INTEGER : number;
    return [...unique.values()].sort((a, b) => sortOrder(seasonOf(a)) - sortOrder(seasonOf(b))
      || (episodeNumber(a) ?? Infinity) - (episodeNumber(b) ?? Infinity));
  }, [current?.meta.type, current?.meta.videos]);
  const seasons = [...new Set(episodeList.map(seasonOf))];
  const episodeResume = current && viewing.find((entry) => cinemaId(entry) === cinemaId(current));
  const suggested = episodeList.find((video) => video.id === selectedEpisode?.id)
    ?? episodeList.find((video) => video.id === episodeResume?.videoId)
    ?? episodeList.find((video) => video.id === current?.meta.defaultVideoId);
  const activeSeason = season !== undefined && seasons.includes(season) ? season
    : suggested ? seasonOf(suggested) : seasons[0];
  const activeSeasonTab = activeSeason === undefined ? undefined : seasonTabId(activeSeason);
  const showSeasonTabs = seasons.length > 1 && activeSeasonTab !== undefined;
  const filteredEpisodes = episodeList.filter((video) => seasonOf(video) === activeSeason);
  const episode = selectedEpisode ?? (suggested && seasonOf(suggested) === activeSeason ? suggested : filteredEpisodes[0]);
  const episodeIndex = episodeList.findIndex((video) => video.id === episode?.id);
  const next = episodeIndex < 0 ? undefined : episodeList[episodeIndex + 1];
  const nextSeason = next && seasonOf(next);
  const nextEpisode = next && (nextSeason === activeSeason || (Number(activeSeason) > 0 && Number(nextSeason) > 0)) ? next : undefined;
  const sourceType = current?.meta.type;
  const isSeries = sourceType === "series";
  // A season of the same title is not a new page: only its episode list changes (see EpisodeList).
  const cinemaPage = useScreenEntry<HTMLElement>(route === "player" ? null : JSON.stringify([
    scene,
  ]));
  // The seasons either side come with the title's details; their pictures are fetched ahead, so
  // a season switch shows its episodes' pictures with the list instead of after it.
  useEffect(() => {
    if (route !== "detail" || activeSeason === undefined) return;
    const order = [...new Set(episodeList.map(seasonOf))];
    const index = order.indexOf(activeSeason);
    const near = new Set([order[index - 1], order[index + 1]].filter((number) => number !== undefined));
    for (const video of episodeList) if (near.has(seasonOf(video))) void decodeArtwork(safeMediaUrl(video.thumbnail));
  }, [route, activeSeason, episodeList]);
  const sourceId = current && (!isSeries || episode) ? playingId(current.meta, episode) : undefined;
  const sourceKey = sourceId && sourceType ? JSON.stringify([sourceType, sourceId, addons.map(({ url }) => url)]) : undefined;
  const matchingSources = sourceKey && sourceResult?.key === sourceKey ? sourceResult : undefined;
  const streams = matchingSources?.streams ?? NO_STREAMS;
  const subtitles = matchingSources?.subtitles ?? NO_SUBTITLES;
  const sourcesLoading = !!sourceKey && !matchingSources;
  const sourcesError = matchingSources?.error;

  useEffect(() => {
    if (!active || !(route === "detail" && !isSeries || route === "sources") || !addonsReady || !sourceKey || !sourceId || !sourceType || matchingSources) return;
    // One request per title: the first sources show as soon as one add-on answers, so the
    // request must outlive the render they cause. A newer title or a retry takes its place.
    if (sourceRequest.current === sourceKey) return;
    sourceRequest.current = sourceKey;
    const key = sourceKey;
    const live = () => sourceRequest.current === key;
    let subtitles = NO_SUBTITLES;
    const subtitlesRead = getSubtitles(addons, sourceType, sourceId).then((found) => { subtitles = found; }, () => {});
    void getStreams(addons, sourceType, sourceId, (streams) => {
      if (live()) setSourceResult({ key, streams, subtitles });
    }).then(async (streams) => {
      await subtitlesRead;
      if (live()) setSourceResult({ key, streams, subtitles });
    }).catch(() => {
      if (live()) setSourceResult({ key, streams: NO_STREAMS, subtitles: NO_SUBTITLES, error: true });
    }).finally(() => { if (live()) sourceRequest.current = undefined; });
  }, [active, route, isSeries, addonsReady, addons, sourceKey, sourceType, sourceId, matchingSources]);

  const highlighted = viewing.find((item) => focused === `history:${cinemaId(item)}`);
  const catalogFocus = shelvesContent.find(({ shelf }) => focused.startsWith(`${shelfId(shelf)}|`));
  const homeFocus = highlighted ?? catalogFocus?.items.find((item) => focused === `${shelfId(catalogFocus.shelf)}|${cinemaId(item)}`);
  const homeItem = section === "home" && !route
    ? hoveredHomeItem ?? homeFocus ?? viewing[0] ?? shelvesContent[0]?.items[0] : undefined;
  const homeMeta = homeItem?.meta;
  const homeOrigin = homeItem?.addon ?? defaultMetaOrigin;
  const homeMetaKey = homeMeta && JSON.stringify([homeOrigin, homeMeta.type, homeMeta.id]);
  const selectedHero = homeMetaKey && hero?.key === homeMetaKey ? hero : undefined;
  const homeDetails = homeMeta && (selectedHero?.details ?? cachedTitleMetadata(homeOrigin, homeMeta));
  const homeTitle = homeDetails?.meta ?? homeMeta;
  const homeBackground = stremioArtwork(homeTitle?.background ?? homeMeta?.background, "background", backdropPixels);
  const homeBackdrop = selectedHero || (homeBackground && decodedArtwork.has(homeBackground)) ? homeBackground : null;
  // Catalogue logos are available immediately. Keep the existing delay for an uncached backdrop.
  useEffect(() => {
    if (!active || !homeMeta || !homeMetaKey) return;
    let live = true;
    const delay = window.setTimeout(() => {
      setHero((previous) => previous?.key === homeMetaKey ? previous : { key: homeMetaKey });
      void getTitleMetadata(homeOrigin, homeMeta).then((details) => {
        if (live) setHero({ key: homeMetaKey, details });
      }, () => {
        if (live) setHero({ key: homeMetaKey, details: null });
      });
    }, 270);
    return () => { live = false; window.clearTimeout(delay); };
  }, [active, homeMeta, homeMetaKey, homeOrigin]);
  useEffect(() => {
    if (!active || !homeItem) return;
    const rows = [viewing, ...shelvesContent.map(({ items }) => items)].filter((row) => row.length);
    const rowIndex = rows.findIndex((row) => row.includes(homeItem));
    const row = rows[rowIndex];
    if (!row) return;
    const column = row.indexOf(homeItem);
    const alongside = (direction: -1 | 1) => {
      const neighbour = rows[rowIndex + direction];
      return neighbour?.[Math.min(column, neighbour.length - 1)];
    };
    const neighbours = new Set([row[column + 1], row[column - 1], alongside(1), alongside(-1), row[column + 2], row[column - 2]]);
    neighbours.delete(homeItem);
    const logos: string[] = [];
    const unresolved: CinemaItem[] = [];
    for (const item of neighbours) {
      if (!item) continue;
      const cached = cachedTitleMetadata(item.addon ?? defaultMetaOrigin, item.meta);
      const logo = safeMediaUrl(cached?.meta.logo ?? item.meta.logo);
      if (logo) logos.push(logo);
      else if (!cached) unresolved.push(item);
    }
    preloadArtwork(logos, "logos");
    let live = true;
    const timer = window.setTimeout(() => {
      // Some catalogs omit logos. Warm the nearest metadata through the same bounded cache
      // as opening the title, after the focus settles briefly, without fetching entire rows.
      for (const item of unresolved.slice(0, 3)) {
        void getTitleMetadata(item.addon ?? defaultMetaOrigin, item.meta).then(({ meta }) => {
          const logo = safeMediaUrl(meta.logo);
          if (!live || !logo) return;
          logos.push(logo);
          preloadArtwork(logos, "logos");
        }).catch(() => {});
      }
    }, 90);
    return () => { live = false; window.clearTimeout(timer); preloadArtwork([], "logos"); };
  }, [active, defaultMetaOrigin, homeItem, shelvesContent, viewing]);
  const itemFromFocus = route === "detail" || route === "sources" ? current : section === "home" ? homeFocus :
    [...saved, ...searchResults, ...(discovered?.items ?? [])].find((item) => focused.endsWith(`|${cinemaId(item)}`));
  const selectedJob = jobs.find((job) => focused === `job:${job.id}`);
  const downloadGroups = useMemo(() => {
    const ordered = [...jobs].reverse();
    const byTitle = (a: CinemaDownload, b: CinemaDownload) => (a.media?.title ?? a.title).localeCompare(b.media?.title ?? b.title, language());
    if (downloadSort === "title") ordered.sort(byTitle);
    if (downloadSort === "year") {
      const year = (job: CinemaDownload) => Number(job.media?.releaseInfo?.match(/\d{4}/)?.[0] ?? 0);
      ordered.sort((a, b) => year(b) - year(a) || byTitle(a, b));
    }
    const groups = new Map<string, CinemaDownload[]>();
    for (const job of ordered) {
      const id = cinemaEpisodeDownload(job) ? `series:${job.mediaId}` : `job:${job.id}`;
      const group = groups.get(id);
      if (group) group.push(job);
      else groups.set(id, [job]);
    }
    return groups;
  }, [jobs, downloadSort]);
  const wheel = Array.from(downloadGroups.entries());
  const wheelIndex = Math.max(0, wheel.findIndex(([id]) => id === (downloadSeries ?? focused)));
  const wheelSelection = wheel[wheelIndex];
  function openDownloadSeries(id: string) {
    setDownloadSeason(undefined);
    setDownloadSeries(id);
  }
  const seriesDownloads = downloadSeries ? downloadGroups.get(downloadSeries) : undefined;
  const downloadSeasons = [...new Set(seriesDownloads?.map((job) => cinemaEpisodeDownload(job)?.season))]
    .sort((a, b) => (a ?? Infinity) - (b ?? Infinity));
  const activeDownloadSeason = downloadSeasons.includes(downloadSeason) ? downloadSeason : downloadSeasons[0];
  useEffect(() => {
    if (downloadSeries && !seriesDownloads) { setDownloadSeries(undefined); setDownloadSeason(undefined); }
  }, [downloadSeries, seriesDownloads]);
  const remember = (id: string) => {
    remembered.current[scene] = id;
    if (scene === "home" && id !== focused) setHoveredHomeItem(undefined);
    if (route === "detail" && id.startsWith("episode:") && activeSeason !== undefined) {
      episodeFocus.current.set(activeSeason, id);
    }
    if (scene === "home") {
      const key = homeRailId(id);
      if (key) homeRailFocus.current.set(key, id);
    }
    setFocused(id);
  };
  // A season's list that is fading out is no longer part of the page.
  const nodes = () => Array.from(viewport.current?.querySelectorAll<HTMLElement>("[data-cinema-focus]:not(:disabled):not([data-leaving] *)") ?? []);
  useLayoutEffect(() => {
    const previous = restoringDetailFocus.current;
    if (!active || modal || route !== "detail" || !previous) return;
    const suggestedId = episode && `episode:${episode.id}`;
    const available = nodes();
    const opening = previous === "opening-episode";
    const requested = opening || previous === "suggested-episode" ? suggestedId : previous;
    let target = previous === "season-first" ? available.find((node) => node.dataset.cinemaFocus?.startsWith("episode:"))
      : previous === "episode-sources"
      ? available.find((node) => node.dataset.cinemaFocus?.startsWith("stream:")) ?? (!sourcesLoading ? available.find((node) => node.dataset.cinemaFocus === suggestedId) : undefined)
      : available.find((node) => node.dataset.cinemaFocus === requested)
      ?? (isSeries && previous.startsWith("stream:") && !sourcesLoading
        ? available.find((node) => node.dataset.cinemaFocus === suggestedId) : undefined)
      ?? (!busy && previous.startsWith("episode:")
        ? available.find((node) => node.dataset.cinemaFocus === suggestedId) : undefined);
    if (opening && target && viewport.current) {
      const bounds = viewport.current.getBoundingClientRect();
      if (target.getBoundingClientRect().bottom > bounds.bottom && !selectedEpisode) {
        target = available.find((node) => node.dataset.cinemaFocus?.startsWith("episode:")) ?? target;
      }
      // The top of an episode is enough to read its selection on a fresh opening. Keep the hero and cast in place.
      const episodeBox = target.getBoundingClientRect();
      const visibleEnd = selectedEpisode ? episodeBox.bottom : episodeBox.top + episodeBox.height / 2;
      if (visibleEnd <= bounds.bottom) firstEpisodeOnScreen.current = target.dataset.cinemaFocus;
    }
    const id = target?.dataset.cinemaFocus;
    if (!target || !id) return;
    const panel = switchingSeason.current ? target.closest<HTMLElement>(".cinema-episode-panel") : null;
    if (panel && viewport.current) {
      // The season's anchor: the same scroll position whatever the season and wherever the page was.
      firstEpisodeOnScreen.current = id;
      const box = viewport.current;
      const top = Math.max(0, Math.round(box.scrollTop + panel.getBoundingClientRect().top - box.getBoundingClientRect().top
        - (Number.parseFloat(getComputedStyle(box).scrollPaddingTop) || 0)));
      if (Math.abs(box.scrollTop - top) > 1) {
        box.scrollTo({ top, behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth" });
      }
    }
    switchingSeason.current = false;
    restoringDetailFocus.current = undefined;
    remember(id);
    target.focus({ preventScroll: true });
    const box = viewport.current;
    if (box && firstEpisodeOnScreen.current !== id && document.documentElement.hasAttribute("data-pointer-navigation")) {
      revealCinemaFocus(box, target);
    }
  }, [active, modal, route, scene, season, episode?.id, selectedEpisode, matchingSources, sourcesLoading, busy]);
  useLayoutEffect(() => {
    if (scene !== "library" || !libraryMount.current || !viewport.current) return;
    libraryMount.current.append(libraryGrid);
    viewport.current.scrollTo({ top: libraryScroll.current, behavior: "instant" });
    returningLibraryFocus.current = remembered.current.library;
    if (remembered.current.library) setFocused(remembered.current.library);
    return () => { libraryGrid.remove(); };
  }, [scene, libraryGrid, savedItems.length > 0]);
  useLayoutEffect(() => {
    const top = detailScroll.current[scene];
    if (top === undefined || !viewport.current) return;
    delete detailScroll.current[scene];
    viewport.current.scrollTo({ top, behavior: "instant" });
  }, [scene]);
  const homeRail = scene === "home" ? homeRailId(focused) : undefined;
  // While Stremio's Home is open, every poster of every row is downloaded and decoded in the background,
  // a few at a time and when the main thread is idle (CinemaArt's preloader), nearest the selection
  // first: its row, then the rows below and above it in turn. The rows that haven't loaded yet follow,
  // their catalogs fetched one at a time; when they arrive their pictures are already there.
  const posterPixels = useRef(0);
  useEffect(() => {
    if (!active || scene !== "home") return;
    return () => {
      preloadArtwork([], "rows");
      preloadArtwork([], "ahead");
    };
  }, [active, scene]);
  useEffect(() => {
    if (!active || scene !== "home") return;
    const sample = viewport.current?.querySelector<HTMLElement>("[data-cinema-home-rail] .cinema-art");
    const pixels = sample ? artworkPixels(sample.offsetWidth) : posterPixels.current;
    if (!pixels) return;
    posterPixels.current = pixels;
    const rows = [{ id: "history", items: viewing as CinemaItem[] }, ...shelvesContent.map(({ shelf, items }) => ({ id: shelfId(shelf), items }))]
      .filter((row) => row.items.length);
    const at = Math.max(0, rows.findIndex((row) => row.id === homeRail));
    const order = rows.map((_, index) => index).sort((a, b) => Math.abs(a - at) - Math.abs(b - at) || b - a);
    preloadArtwork(order.flatMap((index) => rows[index].items.map(({ meta }) => stremioArtwork(meta.poster, "poster", pixels) ?? safeMediaUrl(meta.poster))));
  }, [active, scene, homeRail, viewing, shelvesContent]);
  useEffect(() => {
    if (!active || scene !== "home" || !boardReady) return;
    const upcoming = homePlan.filter((shelf) => !homeByKey.has(shelfResourceId(shelf))).slice(0, homeBatchSize);
    if (!upcoming.length) return;
    let live = true;
    void (async () => {
      const urls: (string | null)[] = [];
      for (const shelf of upcoming) {
        await new Promise((resolve) => window.setTimeout(resolve, 250));
        if (!live) return;
        const page = await getCatalogPage(shelf.addon.url, shelf.catalog, 0, shelf.facet).catch(() => null);
        if (!live || !posterPixels.current) return;
        urls.push(...(page?.items ?? []).slice(0, 12).map((meta) => stremioArtwork(meta.poster, "poster", posterPixels.current) ?? safeMediaUrl(meta.poster)));
        preloadArtwork(urls, "ahead");
      }
    })();
    return () => { live = false; };
  }, [active, scene, boardReady, homePlan, homeByKey]);
  const wideNavigation = direction === "l" || direction === "r";
  const smoothGrid = !route && (section === "discover" || section === "search" || section === "library");
  useLayoutEffect(() => {
    if (!active || !smoothGrid || modal) return;
    const box = viewport.current;
    return () => { if (box) stopGridScroll(box); };
  }, [active, smoothGrid, modal]);
  const sectionHasMenu = !route && (section === "discover" || section === "library" || section === "downloads" && !movingDownloads);
  const downloadInventory = !route && section === "downloads" && !!downloadSeries;
  const scrollToEdge = (bottom: boolean) => {
    const box = viewport.current;
    if (!box) return false;
    const target = bottom ? box.scrollHeight - box.clientHeight : 0;
    if (Math.abs((smoothGrid ? scrollGridTarget(box) : box.scrollTop) - target) < 1) return false;
    const behavior = navigationScrollBehavior(matchMedia("(prefers-reduced-motion: reduce)").matches);
    if (smoothGrid) scrollGridTo(box, target, behavior);
    else box.scrollTo({ top: target, behavior });
    return true;
  };
  useLayoutEffect(() => {
    if (!active || modal || !homeRail) return;
    const box = viewport.current;
    const rails = Array.from(box?.querySelectorAll<HTMLElement>("[data-cinema-home-rail]") ?? []);
    const rail = rails.find((item) => item.dataset.cinemaHomeRail === homeRail);
    if (!box || !rail) return;
    const previous = homeAlignment.current;
    const contentTop = box.scrollTop + rail.getBoundingClientRect().top - box.getBoundingClientRect().top;
    homeAlignment.current = { box, rail, contentTop };
    if (previous?.box === box && previous.rail === rail) {
      // When a slower add-on inserts a row above, keep the same shelf in place before paint.
      // Answers below it do not restart an in-progress scroll or reposition pointer navigation.
      const shift = contentTop - previous.contentTop;
      if (Math.abs(shift) >= 1) box.scrollTo({ top: box.scrollTop + shift, behavior: "instant" });
      return;
    }
    const top = rail === rails[0] ? 0 : contentTop;
    if (previous?.box !== box) { box.scrollTo({ top, behavior: "instant" }); return; }
    box.scrollTo({ top, behavior: navigationScrollBehavior(matchMedia("(prefers-reduced-motion: reduce)").matches) });
  }, [active, modal, homeRail, viewing.length, shelvesContent]);
  useEffect(() => {
    if (!active || modal || route === "player" || scene === "home" || wideNavigation) return;
    // The popup is fading or just restored its own anchor. Keep the existing position until input moves it.
    if (collectionFocus.current?.scene === scene) return;
    const box = viewport.current;
    const available = nodes();
    const current = available.find((item) => item.dataset.cinemaFocus === focused);
    if (!box || !current) return;
    if (scene === "library" && returningLibraryFocus.current) {
      if (returningLibraryFocus.current === focused) return;
      returningLibraryFocus.current = undefined;
    }
    if (firstEpisodeOnScreen.current === focused) {
      firstEpisodeOnScreen.current = undefined;
      return;
    }
    if (route === "detail" && document.documentElement.hasAttribute("data-pointer-navigation")) return;
    const top = current.getBoundingClientRect().top;
    if (Math.abs(top - available[0].getBoundingClientRect().top) < 2) scrollToEdge(false);
    else if (Math.abs(top - available[available.length - 1].getBoundingClientRect().top) < 2) scrollToEdge(true);
    else revealCinemaFocus(box, current, box.clientHeight * 0.18, smoothGrid);
  }, [active, modal, wideNavigation, focused, route, scene, smoothGrid]);
  // Before paint: the first frame of a page already shows its focus, never a frame without it.
  useLayoutEffect(() => {
    if (!active || route === "player" || modal) return;
    const available = nodes();
    const node = available.find((item) => item.dataset.cinemaFocus === remembered.current[scene])
      ?? (scene === "home" && homeRailId(focused)
        ? available.find((item) => item.dataset.cinemaFocus === focused) : undefined)
      // A person who left the narrowed row hands the focus to the last one still in it.
      ?? (remembered.current[scene]?.startsWith("person:")
        ? available.filter((item) => item.dataset.cinemaFocus?.startsWith("person:")).pop() : undefined)
      ?? (route === "detail" && isSeries && episode
        ? available.find((item) => item.dataset.cinemaFocus === `episode:${episode.id}`) : undefined)
      ?? available[0];
    if (node?.dataset.cinemaFocus) {
      if (focused !== node.dataset.cinemaFocus) setFocused(node.dataset.cinemaFocus);
      if (scene === "home" && returningHomeFocus.current) {
        returningHomeFocus.current = false;
        if (node.ownerDocument.activeElement === node.ownerDocument.body) node.focus({ preventScroll: true });
      }
    } else if (focused) setFocused("");
  }, [active, scene, modal, busy, section, genre, kind, discoveryShelf, provider, activeSeason, activeDownloadSeason, jobs.length, saved.length, libraryType, librarySort, viewing.length, activeDiscovery?.items.length, searchResults.length, shelvesContent, matchingSources, episode?.id]);
  const back = () => {
    if (route === "sources") {
      // Back to the list, on the same episode, where the list was.
      restoringDetailFocus.current = episode ? `episode:${episode.id}` : undefined;
      go("detail");
      return;
    }
    if (downloadInventory) {
      setDownloadSeries(undefined);
      setDownloadSeason(undefined);
      return;
    }
    if (route) {
      returningHomeFocus.current = section === "home";
      changeSection(section);
      return;
    }
    return false;
  };
  useInput((action) => {
    collectionFocus.current = undefined;
    if (hoveredHomeItem) setHoveredHomeItem(undefined);
    if (route === "detail" && restoringDetailFocus.current === "opening-episode" &&
        (action === "a" || action === "up" || action === "down" || action === "left" || action === "right")) {
      restoringDetailFocus.current = undefined;
    }
    if (action === "b") return back();
    if (action === "y") {
      changeSection("search");
      remembered.current.search = "search";
      setFocused("search");
      setSearchTyping(true);
      return;
    }
    if (action === "menu" && sectionHasMenu) { setSectionMenu(true); return; }
    if (action === "x") {
      if (highlighted) return removeHistory(highlighted);
      if (itemFromFocus) return saveItem(itemFromFocus);
      if (!route && section === "downloads") {
        if (selectedJob) { setDeleteDirect(true); return setDownloadAction(selectedJob); }
        if (!downloadSeries && focused.startsWith("series:")) return openDownloadSeries(focused);
      }
      return false;
    }
    if (action === "lb" || action === "rb") {
      if (route === "detail" && seasons.length > 1) {
        const next = seasons[seasons.indexOf(activeSeason!) + (action === "rb" ? 1 : -1)];
        if (next === undefined) return "edge";
        return selectSeason(next);
      }
      if (!route && section === "downloads" && downloadSeasons.length > 1) {
        const next = downloadSeasons.indexOf(activeDownloadSeason) + (action === "rb" ? 1 : -1);
        if (next < 0 || next >= downloadSeasons.length) return "edge";
        return setDownloadSeason(downloadSeasons[next]);
      }
      if (route) return false;
      return nextSection(action === "rb" ? 1 : -1);
    }
    if (scene === "home" && (action === "left" || action === "right") && focused) {
      const activeCard = viewport.current?.ownerDocument.activeElement;
      // Repeated taps can arrive before React has committed the focused id.
      const currentCard = activeCard instanceof HTMLElement && viewport.current?.contains(activeCard)
        && activeCard.matches(".cinema-rail .home-shelf-track > [data-cinema-focus]") && !activeCard.closest("[data-leaving]") ? activeCard
        : viewport.current?.querySelector<HTMLElement>(`.cinema-rail .home-shelf-track > [data-cinema-focus="${CSS.escape(focused)}"]`);
      if (currentCard) {
        const sibling = action === "right" ? currentCard.nextElementSibling : currentCard.previousElementSibling;
        if (!(sibling instanceof HTMLElement) || !sibling.dataset.cinemaFocus) return "edge";
        setDirection(action[0]);
        remember(sibling.dataset.cinemaFocus);
        sibling.focus({ preventScroll: true });
        return;
      }
    }
    const elements = nodes();
    const currentNode = elements.find((item) => item.dataset.cinemaFocus === focused) ?? elements[0];
    // The person in focus left the row as it narrowed: the focus goes to the last one still there, and nothing is pressed.
    if (focused.startsWith("person:") && currentNode?.dataset.cinemaFocus !== focused) {
      const stand = elements.filter((item) => item.dataset.cinemaFocus?.startsWith("person:")).pop() ?? currentNode;
      if (stand?.dataset.cinemaFocus) { remember(stand.dataset.cinemaFocus); stand.focus({ preventScroll: true }); }
      return;
    }
    if (action === "a") {
      if (!currentNode) return "edge";
      if (currentNode === searchField.current) { setSearchTyping(true); return; }
      currentNode.focus({ preventScroll: true });
      return currentNode.click();
    }
    if (action !== "up" && action !== "down" && action !== "left" && action !== "right") return false;
    if (scene === "downloads" && !downloadSeries && wheel.length) {
      const activeCover = viewport.current?.ownerDocument.activeElement;
      const activeId = activeCover instanceof HTMLElement && viewport.current?.contains(activeCover)
        && activeCover.matches(".cinema-wheel-cover") ? activeCover.dataset.cinemaFocus : undefined;
      const activeIndex = activeId ? wheel.findIndex(([id]) => id === activeId) : -1;
      const nextIndex = (activeIndex >= 0 ? activeIndex : wheelIndex) + (action === "left" || action === "up" ? -1 : 1);
      const nextId = wheel[nextIndex]?.[0];
      if (!nextId) return "edge";
      const nextCover = elements.find(item => item.dataset.cinemaFocus === nextId);
      if (nextCover) { remember(nextId); nextCover.focus({ preventScroll: true }); }
      return;
    }
    const horizontal = action === "left" || action === "right";
    const seasonRow = currentNode?.dataset.cinemaFocus?.startsWith("season:")
      ? elements.filter((item) => item.dataset.cinemaFocus?.startsWith("season:")) : [];
    const next = currentNode && (horizontal && seasonRow.length
      ? seasonRow[seasonRow.indexOf(currentNode) + (action === "right" ? 1 : -1)]
      : scene === "home" && !horizontal
      ? nextHomeCard(elements, currentNode, action === "down" ? 1 : -1)
      : scene === "search" && action === "down" && currentNode === searchField.current
        ? elements.find((item) => item.dataset.cinemaFocus?.startsWith("search|"))
        : nextCinemaFocus(elements, currentNode, action));
    const destination = !horizontal && next?.dataset.cinemaFocus?.startsWith("season:")
      ? elements.find((item) => item.dataset.cinemaFocus === `season:${activeSeasonTab}`) ?? next : next;
    if (destination?.dataset.cinemaFocus) {
      setDirection(action[0]);
      remember(destination.dataset.cinemaFocus);
      if (destination !== searchField.current) destination.focus({ preventScroll: true });
      return;
    }
    currentNode?.focus({ preventScroll: true });
    if ((action === "up" || action === "down") && scrollToEdge(action === "down")) return;
    return "edge";
  }, Layer.view + 1, active && !modal && route !== "player");

  function nextHomeCard(elements: HTMLElement[], current: HTMLElement, step: number) {
    const rail = current.closest<HTMLElement>("[data-cinema-home-rail]");
    const rails = Array.from(viewport.current?.querySelectorAll<HTMLElement>("[data-cinema-home-rail]") ?? []);
    const sibling = rails[(rail ? rails.indexOf(rail) : -1) + step];
    if (!sibling) return;
    const cards = elements.filter((item) => sibling.contains(item));
    const previous = homeRailFocus.current.get(sibling.dataset.cinemaHomeRail ?? "");
    return cards.find((item) => item.dataset.cinemaFocus === previous) ?? cards[0];
  }

  const hints: Hint[] = [
    ...((route === "detail" && seasons.length > 1 || !route && section === "downloads" && downloadSeasons.length > 1)
      ? [[["lb", "rb"], c("Season"), true] as Hint] : !route ? [[["lb", "rb"], "Tabs"] as Hint] : []),
    ["a", t("Select")],
    ...(highlighted ? [["x", c("Remove from continue watching")] as Hint] : itemFromFocus
      ? [["x", c(isSaved(itemFromFocus) ? "Remove from library" : "Add to library")] as Hint]
      : selectedJob ? [["x", c("Delete download")] as Hint] : []),
    ["y", c("Search")],
    ...(sectionHasMenu ? [["menu", "Options"] as Hint] : []),
    ...(route || downloadInventory ? [["b", "Back"] as Hint] : []),
  ];
  useHints(hints, Layer.view + 1, active && !modal && route !== "player");

  const attrs = (id: string) => ({
    "data-cinema-focus": id,
    onFocus: () => remember(id),
  });
  const button = (id: string, content: ReactNode, run: () => void, selected = false, disabled = false) => <button type="button"
    key={id} className={actionClass(active && focused === id, `aster-row cinema-button${selected ? " is-current" : ""}`)}
    disabled={disabled} onClick={run} {...attrs(id)}>{content}</button>;
  // The tiles' callbacks never change, so a memoised tile is rendered again only when its own state does.
  const cardActions = useRef({ openItem, remember });
  cardActions.current = { openItem, remember };
  const openCard = useCallback<OpenCard>((item, video) => cardActions.current.openItem(item, video), []);
  const focusCard = useCallback((id: string) => cardActions.current.remember(id), []);
  const card = (item: CinemaItem, group: string) => {
    const id = `${group}|${cinemaId(item)}`;
    return <CinemaCard key={id} item={item} id={id} focused={active && id === focused} saved={savedIds.has(cinemaId(item))}
      libraryProfile={group === "saved" ? profile : undefined} onOpen={openCard} onFocusId={focusCard} />;
  };
  const rail = (title: string, group: string, items: CinemaItem[], subtitle?: string, history = false, canFetchMore?: boolean) => <CinemaShelf key={group}
    title={title} subtitle={subtitle} group={group} items={items} history={history} active={active}
    focusedId={homeRailId(focused) === group ? focused : ""} savedIds={savedIds} onOpen={openCard} onFocusId={focusCard}
    onPreview={active && scene === "home" ? setHoveredHomeItem : undefined}
    progressive={canFetchMore !== undefined} rememberedId={canFetchMore !== undefined ? homeRailFocus.current.get(group) : undefined}
    onMore={canFetchMore ? loadMoreShelf : undefined} />;
  const discoveredItems = activeDiscovery?.items ?? [];
  const sourceNames = [...new Set(streams.map((stream) => stream.provider).filter((name): name is string => !!name))];
  const activeProvider = sourceNames.includes(provider) ? provider : "";
  const visibleStreams = activeProvider ? streams.filter((stream) => stream.provider === activeProvider) : streams;
  const detailMeta = route === "detail" || route === "sources" ? current?.meta : undefined;
  // The add-on's credits stay in their slots as faces and extra names arrive.
  const extras = useTitleExtras(route === "detail" ? current?.meta.id : undefined, active, current?.meta.type === "movie");
  const peopleMeta = route === "detail" ? current?.meta : undefined;
  const linkedPeople = useMemo(() => peopleMeta ? creditPeople(peopleMeta, extras?.people) : [], [peopleMeta, extras?.people]);
  // Those the title's own page did not give are looked up by name, so they get a face and can be opened too.
  const namedPeople = useNamedPeople(peopleMeta?.id, linkedPeople, active && !!extras && !extras.pending.people);
  const detailPeople = useMemo(() => peopleMeta && namedPeople?.length ? creditPeople(peopleMeta, [...(extras?.people ?? []), ...namedPeople]) : linkedPeople,
    [peopleMeta, extras?.people, namedPeople, linkedPeople]);
  const waitingForPeople = busy || extras === undefined || !!extras?.pending.people;
  const saga = current?.meta.type === "movie" && extras?.saga && extras.saga.parts.length > 1 ? extras.saga : undefined;
  const hasReviews = !!current?.meta.imdbRating || !!extras?.scores.length;
  // The open title is always part of its own saga, even when the list came without it.
  const sagaParts = useMemo(() => {
    if (!saga || !current) return undefined;
    if (saga.parts.some((part) => part.imdb === current.meta.id)) return saga.parts;
    const released = current.meta.released;
    const day = typeof released === "string" && /^\d{4}-\d{2}-\d{2}(?:$|T)/.test(released) ? released.slice(0, 10) : undefined;
    const timestamp = day ? Date.parse(day) : NaN;
    const releaseDate = Number.isFinite(timestamp) && new Date(timestamp).toISOString().slice(0, 10) === day ? day : undefined;
    const parsedYear = Number.parseInt(releaseDate ?? String(current.meta.releaseInfo ?? current.meta.year ?? ""), 10);
    const year = Number.isFinite(parsedYear) ? parsedYear : undefined;
    const own: CinemaSagaPart = { imdb: current.meta.id, name: current.meta.name, year, releaseDate };
    const place = year === undefined ? -1 : saga.parts.findIndex((part) => {
      if (part.year === undefined || part.year > year) return true;
      return part.year === year && !!releaseDate &&
        (!part.releaseDate || part.releaseDate > releaseDate || releaseDate.startsWith(part.releaseDate + "-"));
    });
    return place < 0 ? [...saga.parts, own] : [...saga.parts.slice(0, place), own, ...saga.parts.slice(place)];
  }, [saga, current]);
  const openPart = (part: CinemaSagaPart) => {
    if (part.imdb !== current?.meta.id) openItem({ meta: { id: part.imdb, type: part.series ? "series" : "movie", name: part.name,
      poster: `https://images.metahub.space/poster/medium/${part.imdb}/img` } });
  };
  const collectionHadFocus = () => document.activeElement === document.body ||
    !!document.activeElement?.closest(".cinema-collection, .cinema-reviews");
  const closeCollection = (origin: string, part?: CinemaSagaPart) => {
    const opensTitle = part && part.imdb !== current?.meta.id;
    collectionFocus.current = !opensTitle && collectionHadFocus() ? { scene, origin } : undefined;
    if (origin === "saga" || origin === "reviews") setExtrasPopup(undefined);
    else setPersonPopup(undefined);
    if (opensTitle) openPart(part);
  };
  const restoreCollectionFocus = () => {
    const pending = collectionFocus.current;
    if (!pending || pending.restored) return;
    if (!active || modal || pending.scene !== scene || !collectionHadFocus()) {
      collectionFocus.current = undefined;
      return;
    }
    const available = nodes();
    const exact = available.find((node) => node.dataset.cinemaFocus === pending.origin);
    const lastPerson = pending.origin.startsWith("person:")
      ? available.findLast((node) => node.dataset.cinemaFocus?.startsWith("person:")) : undefined;
    const target = exact ?? lastPerson ?? available.find((node) => node.dataset.cinemaFocus === "save");
    if (!target?.dataset.cinemaFocus) {
      collectionFocus.current = undefined;
      return;
    }
    pending.restored = true;
    remember(target.dataset.cinemaFocus);
    target.focus({ preventScroll: true });
    // A resize behind the popup can move the anchor out of view. Leave visible anchors in place.
    const box = viewport.current;
    if (box && !document.documentElement.hasAttribute("data-pointer-navigation")) {
      const targetBounds = target.getBoundingClientRect();
      const viewportBounds = box.getBoundingClientRect();
      if (targetBounds.top < viewportBounds.top || targetBounds.bottom > viewportBounds.bottom) revealCinemaFocus(box, target);
    }
  };
  const backdropTrailer = !backdropTrailers || modal || route === "player" ? undefined
    : detailMeta ? trailerId(detailMeta) : selectedHero ? trailerId(homeTitle) : undefined;
  function downloadTitle(job: CinemaDownload) {
    return cinemaEpisodeDownload(job) ? job.media?.title ?? job.title.split(" · ")[0] : job.media?.title ?? job.title;
  }
  function playDownload(job: CinemaDownload) {
    const url = cinemaTorrentMediaUrl(job.id);
    if (!url) { toast(c("Download error"), "warn", "stremio"); return; }
    const id = job.videoId || job.id;
    startPlayer({ id, name: job.media?.type === "movie" ? job.media.title || job.title : job.title,
      url, at: resumeTime(id), subtitles: [], artwork: { ...job.media, local: job.artwork },
      source: job.status === "complete" ? "file" : "torrent", torrentJobId: job.id }, null);
  }
  function activateDownload(job: CinemaDownload) {
    if (job.status === "complete" || job.status === "downloading" && job.streamable) return playDownload(job);
    setDeleteDirect(false);
    setDownloadAction(job);
  }
  const episodeRow = (job: CinemaDownload) => {
    const index = cinemaEpisodeDownload(job)?.episode;
    const episodeTitle = job.media?.episodeTitle ?? job.title.split(" · ").slice(1).join(" · ");
    return button(`job:${job.id}`, <>
      <DownloadArtwork job={job} forEpisode />
      <span><strong>{index != null ? `${c("Episode")} ${index}${episodeTitle ? " · " + episodeTitle : ""}` : episodeTitle || job.title}</strong>
        <TorrentDetails job={job} /></span>
    </>, () => activateDownload(job));
  };
  const title = route && current ? current.meta.name : "Stremio";
  const contextualTitle = c(section === "discover" ? "Discover options" : section === "library" ? "Library options" : "Download options");
  const contentTypes = [{ id: "movie", label: c("Films") }, { id: "series", label: c("Series") }];
  const savePreference = (value: Parameters<typeof patchAster>[0]) => {
    void patchAster(value).catch(() => toast(t("Could not save settings"), "warn", "stremio"));
  };
  const closeFolder = (folder: string | null) => {
    const action = folderPicker;
    const download = pending;
    const origin = pendingActivityOrigin.current;
    pendingActivityOrigin.current = undefined;
    setFolderPicker(null);
    setPending(null);
    if (action === "manage" && folder && folder !== downloadFolder && !savingDestination.current) {
      savingDestination.current = true;
      setMovingDownloads(true);
      void relocateCinemaDownloads(folder).then((destination) => {
        useStore.setState((state) => state.settings ? {
          settings: { ...state.settings, aster: { ...state.settings.aster, cinemaDownloadFolder: destination } },
        } : state);
        return cinemaDownloadJobs().then((items) => setJobs(items.filter((job) => !job.transient)), () => {});
      }).catch((error) => toast(c(String(error) === "cinema-relocation-busy" ? "Pause the active download before changing the folder" : "Could not move downloads"), "warn", "stremio"))
        .finally(() => {
          savingDestination.current = false;
          setMovingDownloads(false);
          if (sectionRef.current === "downloads") setSectionMenu(true);
        });
      return;
    }
    if (action === "manage") { setSectionMenu(true); return; }
    if (!folder) return;
    savingDestination.current = true;
    const previous = useStore.getState().settings;
    const saving = patchAster({ cinemaDownloadFolder: folder });
    const attempted = useStore.getState().settings;
    void saving.then(() => {
      if (action === "download" && download) queue(download, folder, origin);
    }, () => {
      if (attempted === useStore.getState().settings) useStore.setState({ settings: previous });
      toast(t("Could not save settings"), "warn", "stremio");
    }).finally(() => { savingDestination.current = false; });
  };

  if (scene === "library") visitedLibrary.current = true;
  const sourceSection = (route === "detail" && !isSeries || route === "sources") && sourceId && <section className="cinema-source-results" aria-label={c("Playback sources")}>
    <h2>{c("Playback sources")}</h2>
    <AnimatePresence>{sourcesLoading && <AsterSearching key="sources" className="cinema-searching" caption={c("Checking playback sources…")} />}</AnimatePresence>
    {sourcesError && <div className="cinema-source-error">
      <p role="alert">{c("Could not load playback sources")}</p>
      <div className="cinema-tools">{button("retry-sources", c("Retry"), () => setSourceResult(undefined))}</div>
    </div>}
    {sourceNames.length > 1 && <div className="cinema-tools">
      {button("source:all", c("All sources"), () => setProvider(""), !activeProvider)}
      {sourceNames.map((name) => button(`source:${name}`, name, () => setProvider(name), name === activeProvider))}
    </div>}
    <div className="cinema-list">{visibleStreams.map((stream, index) => {
      const downloadAllowed = supportedTorrent(stream);
      const playable = isPlayable(stream);
      const id = "stream:" + (sourceId ?? "") + ":" + activeProvider + ":" + index;
      const watchId = id + ":watch";
      const downloadId = id + ":download";
      return <CinemaSourceRow key={id} details={cinemaStreamDetails(stream, language())} source={stream.provider}
        focusedAction={focused === watchId ? "watch" : focused === downloadId ? "download" : undefined}
        watch={{ id: watchId, onClick: () => pickStream(stream), disabled: !playable }}
        download={downloadAllowed ? { id: downloadId, onClick: () => download(stream, activityOrigin(
          cinemaPage.current?.querySelector(`button[data-cinema-focus="${CSS.escape(downloadId)}"]`),
        )) } : undefined}
        onFocus={remember} />;
    })}</div>
    {!busy && !sourcesLoading && !sourcesError && !visibleStreams.some(isPlayable) && <p>{t("No compatible streams found")}</p>}
  </section>;
  const libraryEmpty = section === "library" && !savedItems.length;
  const downloadsEmpty = section === "downloads" && jobsError === false && !jobs.length && !movingDownloads;
  return <>
    <CinemaLogoGlow />
    {visitedLibrary.current && createPortal(savedItems.map(item => card(item, "saved")), libraryGrid)}
    {/* Always mounted: Home, a title and its sources share one backdrop, which stays still between them. */}
    <CinemaHeroBackdrop active={active} shown={!!detailMeta || !route && section === "home"}
      homePending={homeItem ? selectedHero?.details === undefined : undefined}
      source={detailMeta ? stremioArtwork(detailMeta.background, "background", backdropPixels) : homeBackdrop} trailer={backdropTrailer} />
    {route === "player" && playing ?
      <CinemaPlayer key={playing.id} data={playing} active={active} onClose={closePlayer} seekSeconds={seekSeconds}
        shoulderSeekSeconds={shoulderSeekSeconds}
        onRetry={playbackTorrent.current ? () => {
          const stream = playbackTorrent.current;
          closePlayer();
          if (stream) playTorrent(stream);
        } : undefined}
        onProgress={(position, duration) => record(playing, position, duration)}
        nextEpisode={current && nextEpisode ? () => {
          const progress = lastProgress.current;
          if (progress) record(playing, progress.position, progress.duration, true);
          setPlaying(null);
          closeTransient();
          selectEpisode(nextEpisode);
        } : undefined} /> :
      <section ref={cinemaPage} className="aster-tab-page cinema-page" data-cinema-section={section} data-cinema-route={route || section} data-dir={direction}
        data-cinema-empty={!route && (libraryEmpty || downloadsEmpty) || undefined}>
        {!route &&
          <div className="cinema-tab-navigation">
            <SectionRibbon active={active && !modal && !(section === "downloads" && downloadSeasons.length > 1)}
              preserveSpace={section === "search"}
              items={sections.map((id) => ({ id, label: c(labels[id]) }))} value={section} label={t("Tabs")}
              onSelect={changeSection} showAll />
          </div>}
        {/* Home keeps the title's place from the first frame, so the rows never move down when it arrives. */}
        {!route && section === "home" && <div className="cinema-hero-titles">
          <AnimatePresence initial={false} mode="wait">
            {homeTitle && <motion.div key={homeMetaKey} className="cinema-hero-title" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
              exit={{ opacity: 0, transition: { duration: .1, ease: "easeIn" } }}
              transition={{ duration: heroFade(), ease: "easeOut" }} data-hero-id={homeTitle.id}>
              <TitleMetadata meta={homeTitle} home logoAbsent={homeDetails?.logoAbsent ?? false} />
            </motion.div>}
          </AnimatePresence>
        </div>}
        <SetupScroll className="cinema-scroll" key={!route && section === "downloads" ? section : scene} viewportRef={viewport} frameClassName="is-panel-list cinema-scroll-frame" label={title}>
          {!route && section === "home" && <>
            {viewing.length > 0 && rail(c("Continue watching"), "history", viewing, undefined, true)}
            {shelvesContent.map(({ shelf, items, nextOffset }) => rail(catalogLabel(shelf), shelfId(shelf), items, undefined, false, nextOffset !== null))}
            {!shelvesContent.length && boardReady && <p className="aster-panel-copy">{t("No titles found")}</p>}
            {homeLimit < homePlan.length && <div className="cinema-home-end" ref={homeEnd} aria-hidden="true" />}
          </>}
          {!route && section === "discover" && <>
            {selectedShelf && !officialCatalogs.includes(selectedShelf) && <h2 className="cinema-catalog-name">{catalogLabel(selectedShelf)}</h2>}
            {discoveredItems.length > 0 && <div className="cinema-grid">{discoveredItems.map((item) => card(item, "discover"))}</div>}
            {activeDiscovery?.failed ? <div className="cinema-discover-feedback">
              <p className="aster-panel-copy" role="alert">{c("Could not load this catalog")}</p>
              {button("retry-catalog", c("Retry"), () => loadDiscovery(true))}
            </div> : !discoveredItems.length && (!addonsReady || (discoverKey && !activeDiscovery)
              ? <AsterLoader variant="block" delay={200} /> : <p className="aster-panel-copy" role="status">{t("No titles found")}</p>)}
            {activeDiscovery && activeDiscovery.nextOffset !== null && !activeDiscovery.failed && <>
              {discoveryLoading === JSON.stringify([discoverKey, activeDiscovery.nextOffset]) && <AsterLoader variant="block" delay={200} />}
              <div ref={discoverEnd} className="cinema-home-end" aria-hidden="true" />
            </>}
          </>}
          {!route && section === "search" && <>
            <AsterSearchField ref={searchField} className="aster-view-search" {...attrs("search")} focused={focused === "search"}
              aria-label={c("Search films and series")} placeholder={c("Search films and series")} value={searchText}
              onChange={(event) => setSearchText(event.target.value)} submit={() => performSearch(searchText)} submitLabel={c("Search")} />
            {searchResults.length > 0 && <div className="cinema-grid cinema-search-results">{searchResults.map((item) => card(item, "search"))}</div>}
            {/* A search that waits on the network: Aster with the lens, after 200 ms, fading in and out. */}
            <AnimatePresence>{searchStatus === "loading" && <AsterSearching key="searching" className="cinema-searching" caption={t("Searching…")} />}</AnimatePresence>
            {searchStatus === "failed" && <AsterState kind="error" compact title={t("Could not load the content")} />}
            {query && searchStatus === "idle" && !searchResults.length && <AsterState kind="empty" compact title={t("No titles found")} />}
          </>}
          {!route && section === "library" && <>
            {libraryEmpty ? <AsterState kind="empty" compact className="cinema-empty-state" icon={<AsterIcon name="library" />}
              title={saved.length ? t("No titles found") : c("No saved films or series")} /> : <div ref={libraryMount} />}
          </>}
          {!route && section === "downloads" && <>
            {movingDownloads && <p role="status">{c("Moving downloads…")}</p>}
            {jobsError && <AsterState kind="error" compact title={c("Download error")} />}
            {downloadsEmpty && <AsterState kind="empty" compact className="cinema-empty-state" icon={<AsterIcon name="download" />}
              title={c("No downloads")} />}
            {wheelSelection && <section className="cinema-download-wheel" data-open={!!seriesDownloads}>
              <div className="cinema-download-stage">
                {wheel.map(([id, list], index) => {
                  const distance = index - wheelIndex;
                  const away = Math.abs(distance);
                  if (away > 6) return null;
                  const scale = .34 + .66 * Math.exp(-.9 * (Math.hypot(distance, .3) - .3));
                  const x = Math.sign(distance) * (536 * (1 - Math.exp(-away * .88)) + 54 * away) / 19.2;
                  const item = list.find(job => job.artwork?.poster || job.media?.poster) ?? list[0];
                  const style = { "--wheel-x": x + "cqw", "--wheel-scale": scale, "--wheel-lift": (1 - scale) * .09,
                    "--wheel-light": .35 + .65 * Math.exp(-away*.65), zIndex: 7-away } as CSSProperties;
                  return <button type="button" key={id} {...attrs(id)} style={style} disabled={!!seriesDownloads}
                    tabIndex={away === 0 && !seriesDownloads ? 0 : -1} aria-label={downloadTitle(item)}
                    className={actionClass(active && !seriesDownloads && away === 0, "cinema-card cinema-wheel-cover")}
                    data-central={away === 0 || undefined}
                    onClick={() => id.startsWith("series:") ? openDownloadSeries(id) : activateDownload(item)}>
                    <span className="cinema-poster"><DownloadArtwork job={item} /></span>
                  </button>;
                })}
              </div>
              <div className="cinema-wheel-caption"><h2>{downloadTitle(wheelSelection[1][0])}</h2>
                {!seriesDownloads && wheelSelection[1][0].status !== "complete" && <>
                  <TorrentDetails job={wheelSelection[1][0]} />
                  {!!wheelSelection[1][0].total && <progress value={wheelSelection[1][0].received} max={wheelSelection[1][0].total!} />}
                </>}
              </div>
              {seriesDownloads && <div className="cinema-download-inventory">
                {downloadSeasons.length > 1 ? <SectionRibbon active={active && !modal} preserveSpace={false} items={downloadSeasons.map(number => ({ id: String(number),
                  label: number == null ? c("Unassigned season") : `${c("Season")} ${number}` }))}
                  value={String(activeDownloadSeason)} label={c("Season")} onSelect={id => setDownloadSeason(downloadSeasons.find(n => String(n) === id))} showAll />
                  : <div className="filter-rail"><h2 className="filter is-active cinema-download-season">{activeDownloadSeason == null
                    ? c("Unassigned season") : `${c("Season")} ${activeDownloadSeason}`}</h2></div>}
                {/* As in a title's page, only the episode list changes with the season. */}
                <AnimatePresence mode="popLayout" initial={false}>
                <EpisodeList key={String(activeDownloadSeason)} className="cinema-list">{seriesDownloads.filter(job => cinemaEpisodeDownload(job)?.season === activeDownloadSeason)
                  .sort((a, b) => (cinemaEpisodeDownload(a)?.episode ?? Infinity) - (cinemaEpisodeDownload(b)?.episode ?? Infinity)).map(episodeRow)}</EpisodeList>
                </AnimatePresence>
              </div>}
            </section>}
          </>}
          {route === "detail" && current && <>
            <TitleMetadata meta={current.meta} logoAbsent={opened?.logoAbsent ?? false}
              people={detailPeople.length > 0 || waitingForPeople ? <CinemaPeople people={detailPeople} waiting={waitingForPeople}
                focused={active ? focused : null} attrs={attrs} onOpen={setPersonPopup} /> : undefined}>
              <div className="cinema-tools" {...topActionScroll(viewport)}>
                {button("save", <>
                <svg className="aster-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round">
                  <path d={isSaved(current) ? "M5 12h14" : "M5 12h14m-7-7v14"} />
                </svg>
                <span>{c(isSaved(current) ? "Remove from library" : "Add to library")}</span>
              </>, () => saveItem(current))}
                {hasReviews && button("reviews", <>
                  <svg className="aster-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
                    <path d="m12 4 2.4 5 5.5.7-4 3.8 1 5.4-4.9-2.7-4.9 2.7 1-5.4-4-3.8 5.5-.7Z" />
                  </svg>
                  <span>{c("Reviews")}</span>
                </>, () => setExtrasPopup("reviews"))}
                {saga && button("saga", <>
                  <svg className="aster-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
                    <path d="M4 8h11v12H4ZM7 5h11v12M10 2h11v12" />
                  </svg>
                  <span>{saga.name} · {c("{n} titles", { n: sagaParts?.length ?? saga.parts.length })}</span>
                </>, () => setExtrasPopup("saga"))}</div>
            </TitleMetadata>
            {isSeries && <section className="cinema-episode-panel" aria-label={c("Episodes")}>
              {showSeasonTabs ? <FilterRibbon items={seasons.map((number) => ({ id: seasonTabId(number), label: seasonLabel(number) }))}
                value={activeSeasonTab} label={c("Season")} idPrefix={seasonTabsId} controls={seasonPanelId} showAll buttons={["lb", "rb"]}
                focused={active && !modal && focused.startsWith("season:") ? focused.slice(7) : undefined}
                tabData={(id) => ({ "data-cinema-focus": `season:${id}` })} onFocusTab={(id) => remember(`season:${id}`)}
                onSelect={(id) => {
                  const number = seasons.find((entry) => seasonTabId(entry) === id);
                  if (number !== undefined) selectSeason(number);
                }} /> : activeSeason !== undefined && <h2 className="cinema-episode-season">{seasonLabel(activeSeason)}</h2>}
              {!busy && !filteredEpisodes.length && <p role="status">{c("No episodes available")}</p>}
              {/* Only the list changes with the season: the outgoing one fades out over the incoming one. */}
              <AnimatePresence mode="popLayout" initial={false}>
              <EpisodeList key={String(activeSeason)} id={showSeasonTabs ? seasonPanelId : undefined} role={showSeasonTabs ? "tabpanel" : undefined}
                aria-labelledby={showSeasonTabs ? `${seasonTabsId}-${activeSeasonTab}` : undefined}>{filteredEpisodes.map((video) => {
                const id = `episode:${video.id}`;
                const progress = episodeResume?.videoId === video.id ? episodeResume : undefined;
                const resumable = !!progress || resumeTime(video.id) > 0;
                const overview = episodeOverview(video);
                return <button key={id} type="button" className={actionClass(active && focused === id, "aster-row cinema-episode-row")}
                  onClick={() => selectEpisode(video)} {...attrs(id)}>
                  <EpisodeThumbnail video={video} meta={current.meta} />
                  <span className="cinema-episode-copy">
                    <strong>{video.title || episodeLabel(video)}</strong>
                    <small className="cinema-episode-info">{episodeFacts(video, current.meta)}</small>
                    {overview && <span className="cinema-episode-overview">{overview}</span>}
                  </span>
                  {resumable && <span className="cinema-episode-resume">
                    <small>{c("Continue watching")}</small>
                    {progress && <progress aria-label={c("Continue watching")} value={progress.position} max={progress.duration} />}
                  </span>}
                </button>;
              })}</EpisodeList>
              </AnimatePresence>
            </section>}
            {!isSeries && sourceSection}
          </>}
          {route === "sources" && current && selectedEpisode && <>
            <EpisodeHeading video={selectedEpisode} meta={current.meta} logoAbsent={opened?.logoAbsent ?? false} />
            {sourceSection}
          </>}
          {busy && (route !== "detail" || isSeries && !seasons.length) && <AsterLoader variant="block" delay={200} />}
          {failure && <p role="alert">{failure}</p>}
        </SetupScroll>
      </section>}
    <AnimatePresence onExitComplete={restoreCollectionFocus}>
      {extrasPopup === "reviews" && current && <CinemaReviews key="reviews" title={current.meta.name} imdbRating={current.meta.imdbRating}
        scores={extras?.scores ?? []} loading={extras === undefined || !!extras?.pending.scores} onClose={() => closeCollection("reviews")} />}
      {extrasPopup === "saga" && current && saga && <CinemaCollection key="saga" title={saga.name} parts={sagaParts} current={current.meta.id}
        onClose={() => closeCollection("saga")} onPick={(part) => closeCollection("saga", part)} />}
      {personPopup && current && <CinemaCollection key="person" title={personPopup.name} parts={personParts} current={current.meta.id} filmography
        onClose={() => closeCollection(`person:${personPopup.key}`)} onPick={(part) => closeCollection(`person:${personPopup.key}`, part)} />}
    </AnimatePresence>
    <AnimatePresence>
    {sectionMenu && sectionHasMenu && <CinemaTabOptions title={contextualTitle} onClose={() => setSectionMenu(false)}
      folder={section === "downloads" && cinemaDownloadsAvailable ? { path: downloadFolder, onPick: () => { setSectionMenu(false); setFolderPicker("manage"); } } : undefined}
      fields={section === "discover" ? [
        { id: "type", label: c("Content type"), value: kind, options: contentTypes, onSelect: changeKind },
        ...(selectedShelf ? [{ id: "catalog", label: t("Catalog"), value: shelfId(selectedShelf),
          options: discoverable.map((shelf) => ({ id: shelfId(shelf), label: catalogLabel(shelf) })),
           onSelect: (id: string) => { setDiscoveryShelf(id); setGenre(""); } }] : []),
        ...(genres?.length ? [{ id: "genre", label: c(discoverYear ? "Release year" : facet?.name === "category" ? "Collection" : "Genre"), value: currentGenre,
          options: [...(genreRequired ? [] : [{ id: "", label: c(facet?.name === "category" ? "All collections" : "All genres") }]), ...genres.map((id) => ({ id, label: id }))],
           onSelect: setGenre }] : []),
      ] : section === "library" ? [
        { id: "type", label: c("Content type"), value: libraryType,
          options: [{ id: "all", label: c("All titles") }, ...contentTypes],
          onSelect: (id) => savePreference({ cinemaLibraryType: id === "movie" || id === "series" ? id : "all" }) },
        { id: "sort", label: c("Sort"), value: librarySort,
          options: cinemaLibrarySorts.map((id, index) => ({ id, label: c(["Recently added", "Last watched", "Title", "Most watched"][index]) })),
          onSelect: (id) => savePreference({ cinemaLibrarySort: cinemaLibrarySorts.find((option) => option === id) ?? "recent" }) },
      ] : [{ id: "sort", label: c("Sort"), value: downloadSort,
        options: [{ id: "date", label: c("Download date") }, { id: "title", label: c("Title") }, { id: "year", label: c("Release year") }],
        onSelect: (id) => savePreference({ cinemaDownloadSort: id === "title" || id === "year" ? id : "date" }) }]} />}
    </AnimatePresence>
    {torrentLoading && <CinemaLoading title={torrentLoading.title} artwork={torrentLoading.artwork} error={torrentLoading.error} active={active}
      message={c(torrentLoading.job?.status === "downloading" ? "Buffering" : "Finding torrent sources")}
      sample={torrentLoading.job}
      onRetry={() => playTorrent(torrentLoading.source)}
      onClose={() => { closeTransient(); setTorrentLoading(null); }} />}
    {downloadAction && <CinemaDownloadActions confirmDelete={deleteDirect} job={jobs.find(({ id }) => id === downloadAction.id) ?? downloadAction}
      onAction={(action) => jobAction(downloadAction.id, action)} onClose={() => setDownloadAction(null)} />}
    {folderPicker && <FolderPicker initial={downloadFolder} title={c("Download folder")} onDone={closeFolder}
      footerNote={folderPicker === "download" && !downloadFolder && pending?.media?.type === "movie"
        ? c("This will be the folder for all future movie downloads. Aster will manage it.") : undefined} />}
    {active && !route && section === "search" && searchTyping && <InlineKeyboard search field={searchField} value={searchText}
      onChange={setSearchText} onConfirm={performSearch} onCancel={() => setSearchTyping(false)} />}
  </>;
}
