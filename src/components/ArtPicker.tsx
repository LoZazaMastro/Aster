import { AsterLoader } from "./AsterLoader";
import { AnimatePresence } from "motion/react";
import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { api, toSrc } from "../api";
import { patchAster } from "../aster";
import { artworkProviderChoices, artworkProviderGames, officialSteamArtwork, reviewArtworkChoices } from "../asterApi";
import { artworkDimensions, artworkDimensionsLabel, artworkFormats, artworkMatches, artworkPreviewSources, artworkProportions as proportions, artworkQuality, artworkSources, artworkStyles, artworkTags, defaultArtworkTags,
  sourceContent, sourceSupports, type ArtworkFilters, type ArtworkSize as Size,
  preferredArtworkSource, type ArtworkOption, type ArtworkProduct, type ArtworkProvider } from "../artworkFilters";
import { TextPrompt } from "./TextPrompt";
import { useGridColumns, useScrollFocus } from "../hooks";
import { errorText, language, t } from "../i18n";
import { Layer, useInput } from "../input";
import { useScreenEntry } from "../motion";
import { openAsterSettings } from "../settingsRoute";
import { toast, useStore, publishGameArtwork } from "../store";
import type { Art, ArtChoices, ArtKind, Game } from "../types";
import { AsterIcon } from "./AsterIcon";
import { ArtworkFilterPanel, ArtworkSourceLabel, type ArtworkFilterGroup } from "./ArtworkFilterPanel";
import { artworkAuthor, ArtworkPreview, type ArtworkPreviewAction } from "./ArtworkPreview";
import { FilterRibbon } from "./FilterRibbon";
import { FolderPicker } from "./FolderPicker";
import { Glyph } from "./Glyph";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { FirstVisitGuide, useFirstVisit, type GuideStep } from "./FirstVisitGuide";
import { PanelList, type PanelRow } from "./PanelList";
import { GameWorkspace } from "./GameWorkspace";
import { GamePersonalization } from "./GamePersonalization";
import { SetupScroll } from "./SetupScroll";
import { useArtworkPages } from "./useArtworkPages";
import "./art-saved.css";

type ArtworkTab = "cover" | "square_cover" | "hero" | "logo" | "saved";
type KindMeta = { tab: Exclude<ArtworkTab, "saved">; id: ArtKind; label: string; cols: number; ratio: number };

const COVER = { tab: "cover", id: "cover", label: "Artwork cover", cols: 6, ratio: 2 / 3 } as const;
const BACKGROUND = { tab: "hero", id: "hero", label: "Background", cols: 3, ratio: 16 / 9 } as const;
const LOGO = { tab: "logo", id: "logo", label: "Logo", cols: 4, ratio: 2 } as const;
// Andrea, 10 Dec (E56): the vertical (PC) or original (emulated) cover and the square cover are two tabs,
// each with its own sources, filters and selection, so one never stands in for the other.
const SQUARE_COVER = { tab: "square_cover", id: "square_cover", label: "Square cover", cols: 6, ratio: 1 } as const;
const PC_GAME_KINDS: readonly KindMeta[] = [{ ...COVER, label: "Vertical cover" }, SQUARE_COVER, BACKGROUND, LOGO];
const EMULATED_GAME_KINDS: readonly KindMeta[] = [{ ...COVER, label: "Original cover" }, SQUARE_COVER, BACKGROUND, LOGO];
const ARCADE_GAME_KINDS: readonly KindMeta[] = [COVER, SQUARE_COVER, BACKGROUND, LOGO];
// Andrea, 18 Dec: «sostituisci le icone … con le cover quadrate». An app is dressed with a square cover; its
// program icon stays on the tile until one is chosen.
const APP_KINDS: readonly KindMeta[] = [SQUARE_COVER, BACKGROUND, LOGO];
const SAVED_TAB = { id: "saved", label: "Saved artwork" } as const;

async function imageSize(src: string): Promise<Size> {
  const image = new Image();
  image.referrerPolicy = "no-referrer";
  image.src = src;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    await Promise.race([image.decode(), new Promise<never>((_, reject) => { timer = setTimeout(reject, 7000); })]);
    if (!image.naturalWidth || !image.naturalHeight) throw new Error();
    return { width: image.naturalWidth, height: image.naturalHeight };
  } finally { clearTimeout(timer); }
}

const ART_GUIDE: GuideStep[] = [
  { target: "art-kind", title: "Choose an artwork type", text: "Switch artwork types with the tabs. Your changes are in Saved artwork." },
  { target: "art-source", title: "Choose a source", text: "Open Filters to choose a source, or pick a local image file." },
  { target: "art-saved", above: true, title: "Your saved artwork", text: "This page shows the images you’ve chosen for the game." },
];

const FILE_ICON = <><rect x="3" y="4" width="18" height="16" rx="2.5" /><circle cx="9" cy="10" r="1.8" /><path d="M21 16l-5-5-9 9" /></>;

interface Tile {
  key: string;
  label?: string;
  dimensions?: Size;
  target?: ArtKind;
  srcs?: string[];
  /** The source to save; undefined for the tile that opens the file browser. */
  src?: string | null;
  choice?: ArtworkOption;
  sourceLabel?: string;
  /** Who made the image in use and what they wrote about it, kept from when it was chosen. */
  credit?: ArtworkCredit;
}

/** Andrea, 14 Dec: the image in use keeps where it came from, its author and its description. They are noted
 *  when it is chosen, by game and slot, and shown again on the tile of the image in use and in its preview. */
type ArtworkCredit = { picked: string; source?: string; author?: string; notes?: string; width?: number; height?: number };
const CREDITS = "aster.artwork-credits.v1";
function artworkCredits(): Record<string, ArtworkCredit> {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(CREDITS) ?? "{}");
    return saved && typeof saved === "object" && !Array.isArray(saved) ? saved as Record<string, ArtworkCredit> : {};
  } catch { return {}; }
}
function artworkCredit(game: string, slot: string, picked: string | null) {
  const credit = picked ? artworkCredits()[`${game}|${slot}`] : undefined;
  return credit && typeof credit.picked === "string" && credit.picked === picked ? credit : undefined;
}
function rememberArtworkCredit(game: string, slot: string, picked: string | null | undefined, tile?: Tile) {
  try {
    const credits = artworkCredits();
    const choice = tile?.choice;
    if (picked && choice) credits[`${game}|${slot}`] = { picked, source: tile.sourceLabel, author: choice.author?.name ?? undefined,
      notes: choice.notes ?? undefined, width: choice.width ?? undefined, height: choice.height ?? undefined };
    else delete credits[`${game}|${slot}`];
    localStorage.setItem(CREDITS, JSON.stringify(credits));
  } catch { /* Without storage the image only loses its credit. */ }
}

/**
 * A game's cover, background or logo, picked with a gamepad: community art from SteamGridDB,
 * an image file from this PC, or the store's own art again.
 */
function productLabel(game: ArtworkProduct) {
  return `${game.title}${game.releaseYear ? ` (${game.releaseYear})` : ""}${game.platform ? ` [${game.platform}]` : ""}`;
}

export function ArtPicker({ game, onClose, draft, backdrop }: { game: Game; onClose: () => void; draft?: {
  /** The slot the review opened; the other slots are reachable with the tabs. */
  kind: ArtKind; picked: Partial<Record<ArtKind, string | null>>;
  pick: (src: string | null, importLink: boolean, slot: ArtKind) => Promise<string | null>;
  /** Uses any image as the portrait or square cover, cut from its centre (request 168). */
  force?: (target: "cover" | "square_cover", src: string) => Promise<unknown>;
};
/** Andrea, 11 Dec: the launch window's background is chosen on this same screen, with its filters, backgrounds only. */
backdrop?: { current?: string;
  /** The background Aster found by itself for the launch window, in use while the player has chosen none. */
  automatic?: string;
  /** Saves a copy of the image and uses it; `null`: nothing chosen. Gives back the file now in use. */
  apply: (src: string | null) => Promise<string | void>;
  /** Uses a file Aster already has (the game's artwork background) as it is, without another copy. */
  reuse: (path: string) => Promise<void> } }) {
  const [compact, setCompact] = useState(() => window.matchMedia("(max-width: 720px)").matches);
  useEffect(() => {
    const query = window.matchMedia("(max-width: 720px)");
    const update = () => setCompact(query.matches);
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  const app = game.kind === "app";
  const steam = game.source === "steam";
  const steamAppId = steam ? game.steamAppId ?? Number(game.sourceId) : 0;
  const arcade = game.emulationPlatform === "arcade" || game.emulationPlatform === "fbneo";
  const kinds = backdrop ? [BACKGROUND] : app ? APP_KINDS : arcade ? ARCADE_GAME_KINDS
    : game.emulationPlatform ? EMULATED_GAME_KINDS : PC_GAME_KINDS;
  const savedKinds = kinds;
  const [artTab, setArtTab] = useState<Exclude<ArtworkTab, "saved">>(
    backdrop ? "hero" : draft?.kind === "hero" || draft?.kind === "logo" || draft?.kind === "square_cover" ? draft.kind : "cover");
  const meta = kinds.find(({ tab }) => tab === artTab) ?? kinds[0];
  const kind = meta.id;
  const filterKind = kind === "square_cover" ? "cover" : kind;
  const [found, setFound] = useState<Partial<Record<ArtKind, ArtChoices | string>>>({});
  const [index, setIndex] = useState(0);
  const tabId = useId();
  const defaultSource = useStore((state) => state.settings?.aster?.artworkSources?.[kind]);
  const hasSteamGridDbKey = useStore((state) => !!state.settings?.steamgriddbKey?.trim());
  const [draftSource, setDraftSource] = useState<ArtworkProvider | "local">();
  // Andrea, 11 Dec: an emulated game has no store, so «Store and local files» isn't one of its sources.
  const emulated = !!game.emulationPlatform;
  // A port matched to the record of its first console is looked up there, where its boxes are.
  const artworkPlatform = game.emulationAssociationPlatform ?? game.emulationPlatform;
  // Andrea, 22 Dec: for emulated games only, the original cover opens on LaunchBox and the square cover on
  // SteamGridDB, every time, whatever source Settings names for the other games.
  const emulatedSource = !emulated ? undefined : kind === "cover" ? "launchbox" as const : kind === "square_cover" && hasSteamGridDbKey ? "steamgriddb" as const : undefined;
  // A cover LaunchBox lacks still has to come from somewhere: the player may pick another source here. It
  // lasts while this screen is open, so the next visit opens on the default above again.
  const [emulatedSources, setEmulatedSources] = useState<Partial<Record<ArtKind, ArtworkProvider>>>({});
  const chosenSource = draftSource ?? (emulated ? emulatedSources[kind] : undefined) ?? emulatedSource ?? preferredArtworkSource(defaultSource);
  const preferredSource = emulated && chosenSource === "local" ? undefined : chosenSource;
  const community = preferredSource !== "local";
  const supportsKind = (source: ArtworkProvider) => sourceSupports(source, kind) && !(draft && kind === "cover" && source === "ign");
  const selectedProvider = preferredSource && preferredSource !== "local" && supportsKind(preferredSource) ? preferredSource : "steamgriddb";
  const provider = selectedProvider === "steamgriddb" && !hasSteamGridDbKey && kind === "hero" ? "launchbox" : selectedProvider;
  const steamNeedsKey = provider === "steamgriddb" && !hasSteamGridDbKey;
  const [panel, setPanel] = useState<"filters" | "products" | null>(null);
  const filterButton = useRef<HTMLButtonElement>(null);
  const filterOrigin = useRef<string | null>(null);
  const restoreFilterOrigin = useRef(false);
  const returningFromProducts = useRef(false);
  const [prompt, setPrompt] = useState(false);
  const productPanel = useScreenEntry<HTMLDivElement>(panel === "products" ? "products" : null);
  const [queries, setQueries] = useState<Partial<Record<ArtworkProvider, string>>>({});
  const query = queries[provider] ?? game.name;
  const [providerProducts, setProviderProducts] = useState<Partial<Record<ArtworkProvider, ArtworkProduct>>>({});
  const product = providerProducts[provider];
  const [products, setProducts] = useState<ArtworkProduct[]>([]);
  const [productNote, setProductNote] = useState("");
  const filterKey = provider + ":" + kind;
  const filter = useStore((state) => state.settings?.aster?.artworkFilters?.[filterKey]) ?? {};
  const serverFilter = JSON.stringify(filter);
  const motionFilter = filter.type === "static" || filter.type === "animated" ? filter.type : undefined;
  const motionLabel = motionFilter === "static" ? t("Static") : motionFilter === "animated" ? t("Animated") : null;
  const [dimensions, setDimensions] = useState<Record<string, Size>>({});
  const [officialArt, setOfficialArt] = useState<Art>();
  const [loadedOfficial, setLoadedOfficial] = useState<Partial<Record<ArtKind, string>>>({});
  const [preview, setPreview] = useState<Tile>();
  const tileButtons = useRef(new Map<string, HTMLButtonElement>());
  const rememberSize = (key: string, size: Size) => setDimensions((previous) =>
    previous[key]?.width === size.width && previous[key]?.height === size.height ? previous : { ...previous, [key]: size });
  const [fileKind, setFileKind] = useState<ArtKind | null>(null);
  const [linkKind, setLinkKind] = useState<ArtKind | null>(null);
  const lastLink = useRef("");
  const [busy, setBusy] = useState(false);
  const [layoutEditor, setLayoutEditor] = useState(false);
  const [managing, setManaging] = useState(false);
  const [savedKind, setSavedKind] = useState<ArtKind>(kind);
  const [saved, setSaved] = useState<Partial<Record<ArtKind, string | null>>>();
  const guide = useFirstVisit("artwork");
  const currentGame = useStore((state) => state.games.find((entry) => entry.id === game.id)
    ?? state.catalog.find((entry) => entry.id === game.id) ?? state.storeGames[game.id]) ?? game;
  const covered = useStore((s) => s.overlay !== null || s.launching !== null);
  const management = !draft && !backdrop && (managing || (!guide.complete && guide.index >= 2));
  const activeTab = management ? "saved" : artTab;
  const tabPanel = useScreenEntry<HTMLDivElement>(activeTab);
  const tabs = [...kinds.map(({ tab, label }) => ({ id: tab, label })), ...(draft || backdrop ? [] : [SAVED_TAB])];
  const grid = useRef<HTMLDivElement>(null);
  const savedGrid = useRef<HTMLDivElement>(null);
  const savedViewport = useRef<HTMLDivElement>(null);
  const savedColumns = useGridColumns(savedGrid, management);
  const savedIndex = Math.max(0, savedKinds.findIndex(({ id }) => id === savedKind));
  useScrollFocus(savedViewport, management && !fileKind ? savedKind : null);
  useEffect(() => {
    if (!Number.isInteger(steamAppId) || steamAppId <= 0) return;
    let active = true;
    void officialSteamArtwork(steamAppId).then((art) => { if (active) setOfficialArt(art); }, () => {});
    return () => { active = false; };
  }, [steamAppId]);
  useEffect(() => {
    if (!management || fileKind || linkKind) return;
    savedGrid.current?.querySelector<HTMLButtonElement>(".art-saved-tile.is-focused")?.focus({ preventScroll: true });
  }, [fileKind, linkKind, management, savedKind]);

  useEffect(() => {
    if (management || draft || backdrop || found[kind] !== undefined) return;
    let live = true;
    void api.artChoices(game.id, kind, true)
      .then((choice) => { if (live) setFound((previous) => ({ ...previous, [kind]: choice })); })
      .catch((error) => { if (live) setFound((previous) => ({ ...previous, [kind]: errorText(error) })); });
    return () => { live = false; };
  }, [game.id, kind, found, management, Boolean(draft)]);

  // Only SteamGridDB applies these filters to the request. The other galleries filter the loaded rows.
  const galleryKey = management || !community || steamNeedsKey ? null : JSON.stringify([game.id, provider, kind, query, product?.id,
    provider === "steamgriddb" ? serverFilter : undefined]);
  const { gallery, more, setSentinel } = useArtworkPages(galleryKey, grid, async (cursor) => {
    if (provider !== "steamgriddb") return artworkProviderChoices(provider, kind, query, language(), product?.id, cursor,
      artworkPlatform ?? (game.kind === "app" ? undefined : "windows"));
    const filters = { ...filter, type: filter.type ?? "both" as const };
    const customQuery = query !== game.name ? query : undefined;
    return draft ? reviewArtworkChoices(game.name, kind, false, filters, customQuery, product?.id, cursor)
      : api.artChoices(game.id, kind, false, filters, customQuery, product?.id, cursor);
  });

  useEffect(() => {
    if (panel !== "products") return;
    let live = true;
    setProducts([]);
    setProductNote("…");
    void artworkProviderGames(provider, query, language(), artworkPlatform ?? undefined)
      .then((items) => { if (live) { setProducts(items); setProductNote(items.length ? "" : t("No games found")); } })
      .catch((reason) => { if (live) setProductNote(errorText(reason)); });
    return () => { live = false; };
  }, [panel, provider, query, artworkPlatform]);

  useEffect(() => {
    if (!management || saved) return;
    let active = true;
    void Promise.allSettled(savedKinds.map(async ({ id }) => [id, (await api.artChoices(game.id, id, true)).picked] as const))
      .then((outcomes) => {
        if (!active) return;
        setSaved(Object.fromEntries(outcomes.flatMap((result) => result.status === "fulfilled" ? [result.value] : [])));
        const failure = outcomes.find((result) => result.status === "rejected");
        if (failure) toast(errorText(failure.reason), "warn");
      });
    return () => { active = false; };
  }, [management, saved, game.id, savedKinds]);


  const openSaved = () => { setSavedKind(kind); setManaging(true); };
  const editSaved = (target: ArtKind) => { if (saved) { setSavedKind(target); setFileKind(target); } };

  const advanceGuide = () => {
    if (guide.index < ART_GUIDE.length - 1) return guide.setIndex(guide.index + 1);
    openSaved();
    guide.finish();
  };
  const cols = compact ? Math.min(3, meta.cols) : meta.cols;
  const choices = typeof found[kind] === "object" ? (found[kind] as ArtChoices) : null;
  const error = typeof found[kind] === "string" ? (found[kind] as string) : null;
  // Andrea, 14 Dec: in the launch window's picker the first image is the game's artwork background.
  const artworkBackdrop = backdrop ? game.art.hero : [];
  const picked = backdrop ? backdrop.current ?? backdrop.automatic ?? null : draft ? draft.picked[kind] ?? null : choices?.picked ?? null;
  const officialSources = (kind === "square_cover" ? officialArt?.squareCover : officialArt?.[kind]) ?? [];
  const originalSources = (kind === "square_cover" ? game.art.squareCover ?? [] : game.art[kind]).filter((src) => src !== picked);
  const pickedOfficial = picked ? officialSources.includes(picked) : false;
  const sourceName = artworkSources.find((source) => source.id === provider)?.label ?? "SteamGridDB";
  const galleryMatches = (gallery?.options ?? []).filter((item) => artworkMatches(item, filter, kind, provider));
  // An emulated game has no store: its tile to go back says «Restore the original».
  const storeTile = backdrop ? [] : !draft || originalSources.length || picked ? [{
    key: "store", label: t(draft || emulated ? "Restore the original" : "Store art"), srcs: originalSources, src: null,
  }] : [];
  const usesArtworkBackdrop = !!backdrop && (picked === null || picked === artworkBackdrop[0]);
  const credit = artworkCredit(game.id, backdrop ? "curtain" : kind, picked);
  const tiles: Tile[] = [
    // Andrea, 16 Dec: no «Image link» tile in any artwork picker.
    { key: "file", label: t("Local image file") },
    ...(app && kind === "hero" && !backdrop ? [{ key: "layout", label: t("Background layout") }] : []),
    ...(artworkBackdrop.length ? [{ key: "store", label: t("Artwork background"), srcs: artworkBackdrop, src: null }] : []),
    ...(steam && officialSources.length ? [{ key: "official", label: t("Official Steam artwork"), srcs: officialSources,
      src: loadedOfficial[kind] ?? officialSources[0], target: kind, sourceLabel: "Steam" }] : storeTile),
    ...(picked && !pickedOfficial && !usesArtworkBackdrop ? [{ key: picked, label: backdrop && !backdrop.current ? undefined : t("Your image"),
      srcs: [picked], src: picked, target: kind, credit, sourceLabel: credit?.source,
      dimensions: credit?.width && credit.height ? { width: credit.width, height: credit.height } : undefined }] : []),
    ...galleryMatches.filter((o) => o.url !== picked).map((o) => ({
      key: o.url, srcs: artworkPreviewSources(o, provider === "steamgriddb" && (kind === "cover" || filter.type === "animated")), src: o.url,
      choice: o, sourceLabel: o.sourceLabel ?? sourceName,
      dimensions: o.width && o.height ? { width: o.width, height: o.height } : undefined,
    })),
  ];
  const isCurrent = (tile: Tile) => !!tile.srcs?.length && ((tile.key === "official" && pickedOfficial)
    || (backdrop ? tile.key === "store" ? usesArtworkBackdrop : tile.key === picked : tile.key === (picked ?? "store")));
  const tileSize = (tile: Tile) => {
    const measured = dimensions[[kind, tile.key, ...(tile.srcs ?? [])].join("|")];
    return kind === "hero" ? measured ?? tile.dimensions : tile.dimensions ?? measured;
  };
  const i = Math.min(index, tiles.length - 1);
  useScrollFocus(grid, management ? null : `${kind}:${i}`);


  async function pick(src: string | null, target: ArtKind = kind, importLink = false, forced = false, tile?: Tile) {
    if (busy) return;
    setBusy(true);
    try {
      if (backdrop) {
        // The artwork background is used as the file it is: nothing is downloaded or copied a second time.
        // With a background Aster found by itself in the way, it is named outright; otherwise «none chosen»
        // already means the artwork background, and follows it when it changes.
        if (src === null && backdrop.automatic && artworkBackdrop[0]) await backdrop.reuse(artworkBackdrop[0]);
        else rememberArtworkCredit(game.id, "curtain", (await backdrop.apply(src)) || undefined, tile);
        return;
      }
      if (draft) {
        await draft.pick(src, importLink, target);
        onClose();
        return;
      }
      const result = forced && src && (target === "cover" || target === "square_cover")
        ? await api.setArtForced(game.id, target, src)
        : await api.setArt(game.id, target, src, importLink);
      if (importLink) lastLink.current = "";
      publishGameArtwork(target, result);
      const now = result.picked;
      rememberArtworkCredit(game.id, target, now, tile);
      setFound((previous) => {
        const current = previous[target];
        return { ...previous, [target]: typeof current === "object" ? { ...current, picked: now } : undefined };
      });
      setSaved((items) => items && { ...items, [target]: now });
      const label = t(savedKinds.find(({ id }) => id === target)?.label ?? meta.label);
      toast(src === null && !emulated ? t("{kind}: back to the store's art", { kind: label }) : t("{kind} changed", { kind: label }), "good");
    } catch (error) { toast(errorText(error), "warn"); }
    finally { setBusy(false); }
  }

  function activate(tile: Tile) {
    if (busy) return;
    if (tile.key === "layout") return setLayoutEditor(true);
    if (tile.key === "image-link") return setLinkKind(kind);
    if (tile.src === undefined) return setFileKind(kind);
    if (!isCurrent(tile)) void pick(tile.src, tile.target ?? kind, false, false, tile);
  }
  function openPreview(at: number) {
    const tile = tiles[at];
    if (!tile?.srcs?.length) return "edge" as const;
    setIndex(at);
    setPreview(tile);
  }
  // Andrea: Start on an artwork offers it as either cover, cut from its centre to fill the shape.
  const forcedCoverActions = (tile: Tile): ArtworkPreviewAction[] => {
    const src = tile.choice?.url ?? tile.src ?? tile.srcs?.[0];
    // Andrea (168): also in the emulation review, and from the square cover too, not only the Library's covers.
    if (!src || backdrop || (draft && !draft.force) || (kind !== "cover" && kind !== "square_cover" && kind !== "hero")) return [];
    const force = (target: "cover" | "square_cover") => {
      closePreview();
      if (!draft?.force) return void pick(src, target, false, !game.emulationPlatform || target === "square_cover");
      if (busy) return;
      setBusy(true);
      void draft.force(target, src).then(onClose, (error) => toast(errorText(error), "warn")).finally(() => setBusy(false));
    };
    // E56: each cover has its own tab, so a tab only offers to use the image for the other cover.
    return [
      ...(kind !== "cover" ? [{ button: "x" as const, label: arcade ? "Use as cover" : game.emulationPlatform ? "Force as original cover" : "Force as vertical cover", run: () => force("cover") }] : []),
      ...(kind !== "square_cover" ? [{ button: "y" as const, label: "Force as square cover", run: () => force("square_cover") }] : []),
    ];
  };
  const closePreview = () => {
    const key = preview?.key;
    setPreview(undefined);
    if (key) requestAnimationFrame(() => tileButtons.current.get(key)?.focus({ preventScroll: true }));
  };

  const selectTab = (to: ArtworkTab) => {
    if (to === activeTab) return "edge" as const;
    if (to === "saved") return openSaved();
    setManaging(false);
    if (to !== artTab) {
      setArtTab(to);
      setIndex(0);
    }
  };
  const moveTab = (direction: -1 | 1) => {
    const next = tabs[tabs.findIndex(({ id }) => id === activeTab) + direction];
    return next ? selectTab(next.id) : "edge";
  };
  const openSteamGridDbSettings = () => {
    onClose();
    useStore.setState({ gameMenu: null });
    openAsterSettings("accounts", "artwork-sources");
  };
  const selectSource = (next: ArtworkProvider | "local") => {
    if (next === "steamgriddb" && !hasSteamGridDbKey) return openSteamGridDbSettings();
    if ((community ? provider : "local") === next) return;
    if (draft || backdrop) setDraftSource(next);
    else if (emulatedSource && next !== "local") {
      // Saving it as the source of every game's covers changed nothing here: the default came first again.
      setEmulatedSources((previous) => ({ ...previous, [kind]: next }));
      void api.log("info", `artwork: source ${next} chosen for the ${kind} of an emulated game (default ${emulatedSource})`);
    } else {
      const previous = useStore.getState().settings?.aster?.artworkSources;
      void patchAster({ artworkSources: { ...previous, [kind]: next } }).catch((error) => toast(errorText(error), "warn"));
    }
    setFound({});
    setIndex(0);
  };
  const openFilters = (key: string | null) => {
    filterOrigin.current = key;
    returningFromProducts.current = false;
    setPanel("filters");
  };
  const returnFromProducts = () => {
    returningFromProducts.current = true;
    setPanel("filters");
  };
  const closeFilters = () => {
    restoreFilterOrigin.current = true;
    setPanel(null);
  };
  useLayoutEffect(() => {
    if (panel || !restoreFilterOrigin.current) return;
    restoreFilterOrigin.current = false;
    if (!draft && !backdrop && !guide.complete && !covered) return;
    const key = filterOrigin.current;
    const origin = key == null ? filterButton.current : tileButtons.current.get(key);
    const fallback = tileButtons.current.get(tiles[i].key) ?? filterButton.current;
    (origin ?? fallback)?.focus({ preventScroll: true });
  });
  const setFilter = (change: ArtworkFilters | ((filter: ArtworkFilters) => ArtworkFilters)) => {
    const previous = useStore.getState().settings?.aster?.artworkFilters;
    const value = typeof change === "function" ? change(previous?.[filterKey] ?? {}) : change;
    void patchAster({ artworkFilters: { ...previous, [filterKey]: value } }).catch((error) => toast(errorText(error), "warn"));
    if (provider === "steamgriddb") setFound((previous) => ({ ...previous, [kind]: undefined }));
    setIndex(0);
  };
  const choose = <K extends "content" | "aspect" | "minimum">(id: K, label: string,
    values: ReadonlyArray<readonly [NonNullable<ArtworkFilters[K]>, string]>): ArtworkFilterGroup => ({
    id, title: t(label), style: "choice", options: [
      { id: "all", label: t("All"), selected: filter[id] == null, run: () => setFilter((latest) => ({ ...latest, [id]: undefined })) },
      ...values.map(([value, name]) => ({ id: String(value), label: t(name), selected: filter[id] === value,
        run: () => setFilter((latest) => ({ ...latest, [id]: value })) })),
    ],
  });
  const chooseMultiple = (id: "sizes" | "mimes" | "styles", legacy: "dimensions" | "mime" | "style", label: string,
    values: ReadonlyArray<readonly [string, string]>): ArtworkFilterGroup => {
    const selectedValues = (active: ArtworkFilters) => active[id] ?? (active[legacy] ? [active[legacy]] : undefined);
    const selected = selectedValues(filter);
    return { id, title: t(label), style: "check", options: values.map(([value, name]) => ({
      id: value, label: t(name), selected: !selected || selected.includes(value),
      run: () => setFilter((latest) => {
        const active = selectedValues(latest) ?? values.map(([entry]) => entry);
        const next = active.includes(value) ? active.filter((entry) => entry !== value) : [...active, value];
        if (!next.length) return latest;
        return { ...latest, [legacy]: undefined, [id]: next.length === values.length ? undefined : next };
      }),
    })) };
  };
  const chooseProduct = () => {
    setPanel("products");
  };
  const clearProduct = () => {
    setProviderProducts((previous) => ({ ...previous, [provider]: undefined }));
    setQueries((previous) => ({ ...previous, [provider]: undefined }));
    setFound((previous) => ({ ...previous, [kind]: undefined }));
    setIndex(0);
  };
  const filterGroups: ArtworkFilterGroup[] = [
    { id: "source", title: t("Source"), style: "choice", options: [
      ...artworkSources.filter((source) => supportsKind(source.id)).map(({ id, label }) => ({
        id, label, selected: community && provider === id, run: () => selectSource(id),
      })),
      ...(emulated ? [] : [{ id: "local", label: t("Store and local files"), selected: !community, run: () => selectSource("local") }]),
    ] },
    ...(community ? [
      { id: "game", title: t("Choose a game"), style: "row" as const, options: [
        { id: "game-title", label: product ? productLabel(product) : query, selected: false, run: chooseProduct },
        ...(product || queries[provider] ? [{ id: "reset-game", label: t("Restore automatic match"), selected: false, run: clearProduct }] : []),
      ] },
      ...(!hasSteamGridDbKey ? [{
        id: "settings", title: "SteamGridDB", style: "row" as const,
        options: [{ id: "configure", label: "SteamGridDB API", selected: false, run: openSteamGridDbSettings }],
      }] : []),
      ...(provider === "steamgriddb" ? [
        ...(artworkDimensions[filterKind].length ? [chooseMultiple("sizes", "dimensions", "Resolution",
          artworkDimensions[filterKind].filter((size) => kind !== "square_cover" || ["512x512", "1024x1024"].includes(size))
            .map((size) => [size, size.replace("x", " × ")] as const))] : []),
        chooseMultiple("styles", "style", "Style", artworkStyles[filterKind]),
        { id: "type", title: t("Motion"), style: "choice" as const, options: [
          { id: "all", label: t("All"), selected: !motionFilter, run: () => setFilter((latest) => ({ ...latest, type: undefined })) },
          ...(["static", "animated"] as const).map((mode) => ({
            id: mode, label: t(mode === "static" ? "Static" : "Animated"), selected: motionFilter === mode,
            run: () => setFilter((latest) => ({ ...latest, type: mode })),
          })),
        ] },
        { id: "tags", title: t("Tags"), style: "check" as const, options: artworkTags.map(([tag, name]) => ({
          id: tag, label: t(name), selected: filter.tags?.[tag] ?? defaultArtworkTags[tag],
          run: () => setFilter((latest) => ({ ...latest, tags: { ...latest.tags, [tag]: !(latest.tags?.[tag] ?? defaultArtworkTags[tag]) } })),
        })) },
      ] : []),
      ...(provider === "steamgriddb" || provider === "iidb" ?
        [chooseMultiple("mimes", "mime", "File format", artworkFormats[filterKind])] : []),
      ...(sourceContent.has(provider) && kind === "hero" ?
        [choose("content", "Content type", [["artwork", "Artwork"], ["screenshot", "Screenshot"]])] : []),
      ...(kind === "cover" ? [choose("aspect", "Aspect ratio", [["portrait", "Portrait"], ["square", "Square"], ["landscape", "Landscape"]])] : []),
      choose("minimum", "Minimum resolution", artworkQuality[filterKind].map((value) => [value, `${value} px`] as const)),
    ] : []),
  ];
  useInput(
    (a) => {
      if (busy) return "silent";
      if (a === "lb" || a === "rb") return moveTab(a === "lb" ? -1 : 1);
      if (management) {
        if (a === "a") return saved ? editSaved(savedKind) : "silent";
        if (a === "y") return saved?.[savedKind] ? void pick(null, savedKind) : "edge";
        if (a === "b") return setManaging(false);
        const column = savedIndex % savedColumns;
        const next = a === "left" && column > 0 ? savedIndex - 1
          : a === "right" && column + 1 < savedColumns ? savedIndex + 1
          : a === "up" ? savedIndex - savedColumns : a === "down" ? savedIndex + savedColumns : -1;
        return savedKinds[next] ? setSavedKind(savedKinds[next].id) : "edge";
      }
      switch (a) {
        case "x":
          return openFilters(tiles[i].key);
        case "left":
          return i % cols > 0 ? setIndex(i - 1) : "edge";
        case "right":
          if (i % cols < cols - 1 && i < tiles.length - 1) return setIndex(i + 1);
          if (i === tiles.length - 1 && gallery?.next) { more(); return "silent"; }
          return "edge";
        case "up":
          return i >= cols ? setIndex(i - cols) : "edge";
        case "down":
          if (i + cols < tiles.length) return setIndex(i + cols);
          // A short last row: land on its last tile.
          if (Math.floor(i / cols) < Math.floor((tiles.length - 1) / cols)) return setIndex(tiles.length - 1);
          if (gallery?.next) { more(); return "silent"; }
          return "edge";
        case "a":
          if (tiles[i]) activate(tiles[i]);
          return;
        case "menu":
          return openPreview(i);
        case "b":
          return onClose();
        default:
          return "silent";
      }
    },
    Layer.modal,
    !fileKind && !linkKind && !layoutEditor && !panel && !preview,
  );
  const hints: Hint[] = management
    ? [["a", "Local image file"], [["lb", "rb"], "Kind"], ...(saved?.[savedKind] ? [["y", "Restore the original"] as Hint] : []), ["b", "Back"]]
    : [["a", tiles[i]?.key === "image-link" ? "Image link" : "Use"], ...(tiles[i]?.srcs?.length ? [["menu", "Artwork preview"] as Hint] : []), ...(backdrop ? [] : [[["lb", "rb"], "Kind"] as Hint]),
      ["x", "Filters"], ["b", "Back"]];
  useHints(hints, Layer.modal, !fileKind && !linkKind && !layoutEditor && !panel && !preview);
  const guideOverlay = !draft && !backdrop && !guide.complete && !covered && !panel && !fileKind && !linkKind && !preview && <FirstVisitGuide steps={ART_GUIDE} index={guide.index}
    onAdvance={advanceGuide} onBack={() => guide.index > 0 ? guide.setIndex(guide.index - 1) : onClose()} />;

  const imagePicker = fileKind && <FolderPicker mode="image" title={t("Pick an image")} onDone={async (path) => {
    setFileKind(null);
    if (!path) return;
    if (draft || fileKind !== "square_cover") return pick(path, fileKind);
    setBusy(true);
    let size: Size | undefined;
    try { size = await imageSize(toSrc(path)).catch(() => undefined); } finally { setBusy(false); }
    if (size && size.width !== size.height) return toast(t("Choose a square image for the square cover"), "warn");
    await pick(path, fileKind);
  }} />;

  const savedArtwork = management && (
    <SetupScroll label={t("Saved artwork")} className="art-saved-scroll" frameClassName="is-panel-list" viewportRef={savedViewport}>
      {busy && <div className="artpick-status" role="status"><AsterLoader decorative />{t("Applying artwork…")}</div>}
      <div ref={savedGrid} className="art-saved-grid" data-guide-target="art-saved" data-app={app || undefined}>
        {savedKinds.map(({ id, label, ratio }) => {
          const selected = id === savedKind;
          const custom = saved?.[id];
          const originals = id === "square_cover" ? currentGame.art.squareCover ?? [] : currentGame.art[id];
          const sources = [...new Set([...(custom ? [custom] : []), ...originals])];
          const sizeKey = [id, ...sources].join("|");
          const size = dimensions[sizeKey];
          return <div key={id} className="art-saved-item" data-art-saved={id}>
            <button type="button" className={`art-saved-tile${selected ? " is-focused" : ""}`}
              disabled={busy}
              onFocus={() => setSavedKind(id)} onClick={() => editSaved(id)}>
              <span className="art-saved-media" style={proportions(ratio, size)}>
                <Img srcs={sources} className="art-saved-image"
                  onLoad={(_src, size) => rememberSize(sizeKey, size)} fallback={<span aria-hidden="true">—</span>} />
              </span>
              <span className="art-saved-meta">
                <strong>{t(label)}</strong><span>{t(custom ? "Your image" : sources.length ? "Store art" : "No image")}</span>
                {size && <small>{size.width} × {size.height} px</small>}
              </span>
            </button>
            {custom && <button type="button" className="art-saved-restore" disabled={busy}
              aria-label={`${t("Restore the original")} · ${t(label)}`}
              onFocus={() => setSavedKind(id)} onClick={() => void pick(null, id)}>
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M4 7v5h5M4.8 11a7.5 7.5 0 1 1 .9 5" />
              </svg>
            </button>}
          </div>;
        })}
      </div>
    </SetupScroll>
  );

  const providerLabel = <ArtworkSourceLabel source={provider} label={sourceName} />;
  const menuRows: PanelRow[] = [
    { id: "query", label: t("Search"), value: query, run: () => setPrompt(true) },
    ...products.map((entry) => ({
      id: entry.id, label: productLabel(entry), value: entry.id === product?.id ? t("Selected") : undefined,
      run: () => {
        setProviderProducts((previous) => ({ ...previous, [provider]: entry }));
        if (provider === "steamgriddb") setFound((previous) => ({ ...previous, [kind]: undefined }));
        setIndex(0);
        returnFromProducts();
      },
    })),
  ];
  const note = !community ? ""
    : guideOverlay && guide.index === 1 ? providerLabel
    : steamNeedsKey || gallery?.connected === false ? t("Connect SteamGridDB in Settings to pick from thousands of covers, backgrounds and logos")
    : gallery?.error ?? (provider !== "steamgriddb"
      ? (galleryMatches.length ? providerLabel
        : gallery && !gallery.next ? t("No artwork found") : null)
      : error ?? (galleryMatches.length
        ? providerLabel
        : gallery && !gallery.next ? t("No SteamGridDB artwork matches this category and filters") : null));

  if (layoutEditor) return <GamePersonalization game={currentGame} onClose={() => setLayoutEditor(false)} />;

  return (
    <>
      <GameWorkspace game={currentGame} title={t(backdrop ? "Launch window background" : "Artwork")} entryKey={panel || preview || fileKind ? null : "gallery"}>
        <div className="artpick" data-review-artwork-picker={draft?.kind} aria-busy={busy || undefined} inert={!!preview || !!panel || !!linkKind}>
          {!backdrop && <div className="art-kind-tabs" data-guide-target="art-kind">
            <FilterRibbon appearance="text" items={tabs.map((tab) => ({ ...tab, label: t(tab.label) }))} value={activeTab}
              label={t("Artwork")} buttons={["lb", "rb"]} onSelect={selectTab} showAll
              tabData={id => ({ "data-guide-anchor": id === activeTab ? "" : undefined })}
              idPrefix={tabId} controls={tabId + "-artwork"} />
          </div>}

          <div id={tabId + "-artwork"} className="artpick-panel" role="tabpanel" aria-labelledby={tabId + "-" + activeTab}>
            <div key={activeTab} ref={tabPanel} className="artpick-panel" data-kind={activeTab}>
              {management ? savedArtwork : <>
                <div className="artpick-status-row" data-guide-target="art-source">
                  <div className="artpick-status" role="status">{busy ? <><AsterLoader decorative />{t("Applying artwork…")}</> : note ?? (
                    <AsterLoader variant="block" delay={200} />
                  )}</div>
                  {gallery?.error && <button className="setting artpick-key-action" type="button" onClick={more}>{t("Retry")}</button>}
                  <button ref={filterButton} type="button" className="setting artpick-key-action artpick-filter-action"
                    onClick={() => openFilters(null)}>
                    <span aria-hidden="true"><Glyph b="x" /></span>
                    {community && provider === "steamgriddb" && motionLabel ? `${t("Filters")} · ${motionLabel}` : t("Filters")}
                  </button>
                </div>

                <div className="artpick-grid-size" style={{ "--cols": cols } as CSSProperties}>
                  <SetupScroll className="artpick-grid" frameClassName="is-panel-list artpick-gallery" viewportRef={grid} label={t(meta.label)}>
                    {tiles.map((tile, n) => {
                      const sizeKey = [kind, tile.key, ...(tile.srcs ?? [])].join("|");
                      const size = tileSize(tile);
                      const author = tile.sourceLabel === "SteamGridDB" ? artworkAuthor(tile.choice?.author?.name ?? tile.credit?.author) : undefined;
                      return <div className="artpick-entry" key={tile.key} data-ui-context={tile.srcs?.length ? "" : undefined} onContextMenu={(event) => {
                        if (!tile.srcs?.length) return;
                        event.preventDefault();
                        openPreview(n);
                      }}>
                        <button type="button"
                          ref={(node) => { if (node) tileButtons.current.set(tile.key, node); else tileButtons.current.delete(tile.key); }}
                          className={`artpick-tile artpick-proportional ${n === i ? "is-focused" : ""} ${isCurrent(tile) ? "is-current" : ""}`}
                          style={proportions(tile.target === "square_cover" ? SQUARE_COVER.ratio : meta.ratio, size)}
                          aria-label={tile.label ?? `${t(meta.label)} ${n + 1}`}
                          onFocus={() => setIndex(n)}
                          onClick={() => {
                            setIndex(n);
                            activate(tile);
                          }}
                        >
                          {tile.srcs ? (
                            <Img srcs={tile.srcs} className="artpick-img artwork-proportional-img" showLoading lazy
                              hero={kind === "hero" ? tile.choice?.url ?? true : undefined}
                              onLoad={(_source, size, cropped, original) => {
                                rememberSize(sizeKey, cropped ? size : tile.dimensions ?? size);
                                if (tile.key === "official") setLoadedOfficial((prev) => prev[kind] === original ? prev : { ...prev, [kind]: original });
                              }} fallback={<span className="artpick-empty">{tile.key === "store" ? t("None") : ""}</span>} />
                          ) : tile.key === "layout" ? <AsterIcon name="layoutWide" />
                            : tile.key === "image-link" ? <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" aria-hidden="true">
                              <path d="m9 15 6-6m-4-1 2-2a4.2 4.2 0 0 1 6 6l-2 2m-4 2-2 2a4.2 4.2 0 0 1-6-6l2-2" />
                            </svg> : (
                            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
                              {FILE_ICON}
                            </svg>
                          )}
                          {tile.label && <span className={tile.srcs ? "artpick-label" : undefined}>{tile.label}</span>}
                          {isCurrent(tile) && (
                            <span className="artpick-check">
                              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round">
                                <path d="M5 12.5l4.5 4.5L19 7.5" />
                              </svg>
                            </span>
                          )}
                        </button>
                        {!!tile.srcs?.length && <button type="button" className="artpick-preview-button" aria-label={t("Artwork preview")}
                          onFocus={() => setIndex(n)} onClick={() => openPreview(n)}>
                          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true"><path d="M8 4H4v4m12-4h4v4M4 16v4h4m12-4v4h-4" /></svg>
                        </button>}
                        {(size || author) && <span className="artpick-dimensions">
                          <span>{size ? artworkDimensionsLabel(size) : t("Dimensions not specified")}</span>
                          {author && <span className="artpick-author" title={author}>{author}</span>}
                        </span>}
                      </div>;
                    })}
                    {gallery?.next && <div ref={setSentinel} style={{ gridColumn: "1 / -1", minHeight: 1 }}>
                      {gallery.loading && !!gallery.options.length && <AsterLoader variant="block" delay={200} />}
                    </div>}
                  </SetupScroll>
                </div>
              </>}
            </div>
          </div>
        </div>
      </GameWorkspace>
      <AnimatePresence>{preview && <ArtworkPreview key={preview.key}
        image={{ sources: preview.choice ? [preview.choice.url] : preview.srcs ?? [], hero: kind === "hero",
          source: preview.sourceLabel, dimensions: tileSize(preview),
          author: preview.sourceLabel === "SteamGridDB" ? artworkAuthor(preview.choice?.author?.name ?? preview.credit?.author) : undefined,
          notes: preview.choice?.notes ?? preview.credit?.notes }}
        onClose={closePreview} onApply={isCurrent(preview) ? undefined : () => { closePreview(); activate(preview); }}
        actions={forcedCoverActions(preview)} />}</AnimatePresence>
      {guideOverlay}
      {imagePicker}
      {linkKind && <TextPrompt title={t("Image link")} hint={t("Choose a public HTTPS image up to 6 MB")}
        initial={lastLink.current} maxLength={4096} onDone={value => {
          setLinkKind(null);
          if (value === null) return;
          lastLink.current = value.trim();
          if (!/^https:\/\//i.test(lastLink.current)) {
            toast(t("Choose a public HTTPS image up to 6 MB"), "warn");
            return;
          }
          void pick(lastLink.current, linkKind, true);
        }} />}
      <AnimatePresence>{panel === "filters" && <ArtworkFilterPanel key="filters" groups={filterGroups} close={closeFilters} active={!prompt}
        returningFromProducts={returningFromProducts.current}
        reset={serverFilter !== "{}" || !community || provider !== "steamgriddb" ? () => {
          if (community) setFilter({});
          if (!community || provider !== "steamgriddb") selectSource("steamgriddb");
        } : undefined} />}</AnimatePresence>
      {panel === "products" && createPortal(<div ref={productPanel} className="artpick-products" inert={prompt}><PanelList entryAnimation={false} initialId={product?.id} inputPriority={Layer.modal + 3} title={t("Choose a game")} rows={menuRows} active={!prompt} themedScroll syncFocus onClose={returnFromProducts}>
        {productNote === "…" ? <AsterLoader variant="block" delay={200} />
          : productNote && <p role="status" className="artpick-status">{productNote}</p>}
      </PanelList></div>, document.querySelector(".app") ?? document.body)}
      {prompt && <TextPrompt title={t("Search")} initial={query} hint="" onDone={(value) => {
        setPrompt(false);
        if (value == null) return;
        const title = value.trim() || game.name;
        if (title === query && !gallery?.error && !(provider === "steamgriddb" && error)) return;
        setQueries((previous) => ({ ...previous, [provider]: title }));
        if (provider === "steamgriddb") setFound((previous) => ({ ...previous, [kind]: undefined }));
        setProviderProducts((previous) => ({ ...previous, [provider]: undefined }));
        setIndex(0);
      }} />}
    </>
  );
}
