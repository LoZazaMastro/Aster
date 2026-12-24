import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { useActivityTransfers } from "../activityTransfers";
import { createPortal } from "react-dom";
import { patchAster } from "../aster";
import { emulationAssociationMetadata, prepareReviewArtwork, type GameAssociation } from "../asterApi";
import { api } from "../api";
import { configuredEmulationRoots, createEmulationLibrary, emulationBiosSource, emulationCatalog, emulationPathKey as pathKey, inspectEmulationRom, startEmulationCatalogScan, uniqueEmulationRoots,
  type EmulationConsole, type EmulationGraphicsPreferences, type EmulationRom, type EmulationScanProgress } from "../emulationCatalog";
import { biosFolderSweep, discoverEmulators, downloadTexturePacks, emulatedGameSettings, emulationTextureLibrary, emulatorPresets, folderOf, onBiosFolder,
  openBiosFolder, persistEmulatorProfiles, type BiosFolderReport, type DiscoveredRomPlatform, type LibraryTexturePack } from "../emulator";
import { useGridColumns, useScrollFocus, useWindow } from "../hooks";
import { errorText, locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease, screenEntryDuration } from "../motion";
import { usePanelEntry } from "../panelMotion";
import { useStore } from "../store";
import type { EmulationPreferences, Game } from "../types";
import { ArtPicker } from "./ArtPicker";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { AsterProgress } from "./AsterProgress";
import { CoverPlaceholder, legacyReviewCrop } from "./Cover";
import { EMULATION_AUDIO_LAYOUTS, EmulationAudio } from "./EmulationAudio";
import { byConsoleName, EmulationConsoleMark, emulationConsoleName, hasEmulationConsoleWordmark } from "./EmulationConsoleMark";
import { EmulationCrtArt, EmulationIntroArt, EmulationMagicArt } from "./EmulationIntroArt";
import { EmulationSystemFiles, SettingsSystemFiles } from "./EmulationSystemFiles";
import { DEFAULT_EMULATION_GRAPHICS, EMULATION_GRAPHICS_OPTIONS, EMULATION_GRAPHICS_PRESETS, EmulationGraphicsControls, withEmulationGraphicsPreset } from "./EmulationGraphicsControls";
import { FolderIcon, FolderPicker } from "./FolderPicker";
import { GuidedEmulationSetup } from "./GuidedEmulationSetup";
import { GameAssociationPicker } from "./GameAssociationPicker";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { SetupAction } from "./SetupAction";
import { SetupCheck } from "./SetupCheck";
import { SetupScroll } from "./SetupScroll";
import { TextPrompt } from "./TextPrompt";
import "./setup-emulation.css";

/** "offer": a console found at startup with no emulator yet (Andrea, E20): only that console, from its folder. */
type SettingsEntry = "addConsoles" | "library" | "platform" | "search" | "offer";
const setupTitle = (entry?: SettingsEntry) => t(entry === "addConsoles" ? "Add new consoles"
  : entry === "platform" || entry === "offer" ? "Add an emulation platform" : "Set up your emulation library");
type Props = { onBack: () => void; onNext: () => void; settingsEntry?: SettingsEntry; searchFolder?: string; onGuideChange?: (scene: string | null) => void };
type SearchPage = "intro" | "placeFiles" | "platformFolder";
type Page = SearchPage | "platform" | "prepare" | "romConsole" | "scanning" | "consoles" | "details" | "properties" | "consoleSetup" | "biosCheck" | "bios" | "graphics" | "enhancements";
type Controls = { id: string; run?: () => void; review?: () => void };
type Focus = { "data-emulation-focus": string; onFocus: () => void; tabIndex: number };
type SearchRequest = { roots: string[]; platform?: string };

const initialPreferences: EmulationPreferences = { roots: [], ...DEFAULT_EMULATION_GRAPHICS };
const unassigned = "unassigned";
let runningSetupScan: ReturnType<typeof startEmulationCatalogScan> | null = null;

const reviewPathKey = (path: string) => pathKey(path).replace(/^\\\\\?\\/, "");
const inReviewedFolder = (path: string, folder: string) => reviewPathKey(path).startsWith(reviewPathKey(folder) + "\\");

export function EmulationLibrarySetup({ entry, onClose, onBack = onClose, searchFolder }: {
  entry: SettingsEntry; onClose: () => void; onBack?: () => void; searchFolder?: string;
}) {
  const animateEntry = usePanelEntry();
  // The first setup saves emulators on its way: the flow stays the one that was opened until it closes.
  const [opened] = useState(entry);
  entry = opened;
  const shell = document.querySelector(".app");
  const content = <div className={"setup setup-emulation-settings" + (animateEntry ? " aster-screen-enter" : "")} role="dialog" aria-modal="true" data-settings-dialog-surface
    aria-label={setupTitle(entry)}>
    <div className="setup-step is-emulation"><SetupEmulation settingsEntry={entry} searchFolder={searchFolder} onBack={onBack} onNext={onClose} /></div>
  </div>;
  return shell ? createPortal(content, shell) : content;
}

const artworkLabels = {
  square: "Review square cover",
  portrait: "Original cover",
  landscape: "Background",
  logo: "Logo",
} as const;

const artworkSlots = { square: "square_cover", portrait: "cover", landscape: "hero", logo: "logo" } as const;
type ReviewArtworkKind = keyof typeof artworkSlots;

function arcadeCoverLabel(game: EmulationRom) {
  if (game.platform !== "arcade" && game.platform !== "fbneo") return undefined;
  switch (game.metadata?.arcadeCoverKind) {
    case "box": return "Original cover";
    case "flyer": return "Arcade flyer";
    case "reconstruction": return "Reconstructed cover";
    case "fanart": return "Fan cover";
    default: return "Artwork cover";
  }
}

function ReviewArtwork({ kind, sources, custom, arcadeLabel, focus, selected, loading, onOpen }: {
  arcadeLabel?: string;
  kind: ReviewArtworkKind; sources: string[]; custom?: string; focus: Focus; selected: boolean; loading?: boolean; onOpen: () => void;
}) {
  const artwork = custom ? [custom] : sources;
  const label = kind === "portrait" && arcadeLabel
    ? custom || sources.length !== 1 ? "Artwork cover" : arcadeLabel
    : artworkLabels[kind];
  const imageKey = artwork.join("|");
  const [dimensions, setDimensions] = useState<{ key: string; ratio: number }>();
  const ratio = kind === "portrait" && dimensions?.key === imageKey ? dimensions.ratio : undefined;
  return <figure className="setup-emulation-artwork" data-review-artwork={kind}>
    <button type="button" className={`setup-emulation-artwork-preview${selected ? " is-focused" : ""}`} {...focus}
      style={ratio ? { aspectRatio: ratio, width: `min(100%, calc(var(--review-cover-edge) * ${Math.min(1.65, ratio)}))` } : undefined}
      aria-label={t(label)} onClick={onOpen}>
      <Img srcs={artwork} className={"is-" + kind} hero={kind === "landscape" ? true : undefined}
        requireShape={kind === "landscape" && !custom ? "landscape" : undefined}
        onLoad={kind === "portrait" ? (_, { width, height }) => setDimensions({ key: imageKey, ratio: width / height }) : undefined}
        fallback={loading ? <AsterLoader decorative /> : <span>{t("Review artwork unavailable")}</span>} />
    </button>
    <figcaption>{t(label)}</figcaption>
  </figure>;
}

function gameCount(n: number) {
  return n === 1 ? t("1 game") : t("{n} games", { n }).replace(String(n), new Intl.NumberFormat(locale()).format(n));
}

function EmulationFolderTree({ path }: { path: string }) {
  return <figure className="setup-emulation-folder-tree" aria-label={t("Emulation folder structure")}>
    <figcaption title={path}><FolderIcon /><code>Emulation</code></figcaption>
    <ul>
      <li><span><FolderIcon /><code>roms</code><span>{t("Console games")}</span></span>
        <ul><li><span><FolderIcon /><code>psx</code><span>PlayStation (PSX)</span></span>
          <ul className="setup-emulation-folder-files">
            <li><span><AsterIcon name="gamepad" /><code>Crash Bandicoot.cue</code></span></li>
            <li><span><AsterIcon name="gamepad" /><code>Crash Bandicoot.bin</code></span></li>
          </ul>
        </li></ul>
      </li>
      <li><span><FolderIcon /><code>bios</code><span>{t("Console BIOS files")}</span></span></li>
      <li><span><FolderIcon /><code>saves</code><span>{t("Emulator save files")}</span></span></li>
      <li><span><FolderIcon /><code>storage</code><span>{t("Emulator data")}</span></span></li>
      <li><span><FolderIcon /><code>tools</code><span>{t("Emulator tools")}</span></span></li>
    </ul>
  </figure>;
}

function FocusRow({ title, icon, count, note, checked, focus, onClick, review, consoleId, gamePath, folder }: {
  title: string; icon?: ReactNode; count?: string; note?: string; checked?: boolean; focus: Focus;
  onClick?: () => void; review?: () => void; consoleId?: string; gamePath?: string; folder?: boolean;
}) {
  return <motion.li className="setup-emulation-row" initial={consoleId ? { opacity: 0 } : false} animate={{ opacity: 1 }}
    exit={{ opacity: 0 }} transition={{ duration: screenEntryDuration, ease }}>
    <button type="button" {...focus} className={"aster-row setup-emulation-row-control" + (focus.tabIndex === 0 ? " is-focused" : "")}
      data-emulation-console={consoleId} data-emulation-game={gamePath} data-emulation-action={folder ? "folder" : undefined}
      role={checked === undefined ? undefined : "switch"} aria-checked={checked} aria-disabled={!onClick || undefined}
      onClick={onClick} title={title}>
      {icon && <span className="setup-emulation-icon" aria-hidden="true">{icon}</span>}
      <strong>{title}</strong>
      {count && <span className="setup-store-count">{count}</span>}
      {note && <span className="setup-note">{note}</span>}
      {checked !== undefined && <span className={checked ? "switch on" : "switch"} aria-hidden="true"><span /></span>}
    </button>
    {review && <button type="button" className="icon-btn setup-emulation-review" tabIndex={-1}
      data-emulation-review={consoleId} title={t("Review console")} aria-label={t("Review console")} onClick={review}>
      <AsterIcon name="collection" />
    </button>}
  </motion.li>;
}

function ReviewTitle({ title }: { title: string }) {
  const viewport = useRef<HTMLSpanElement>(null);
  const text = useRef<HTMLElement>(null);
  useEffect(() => {
    const frame = viewport.current;
    const content = text.current;
    if (!frame || !content) return;
    const motionPreference = matchMedia("(prefers-reduced-motion: reduce)");
    let visible = false;
    let animation: Animation | undefined;
    const measure = () => {
      animation?.cancel();
      const overflow = content.offsetHeight - frame.clientHeight;
      if (!visible || overflow <= 1 || motionPreference.matches) return;
      const travel = Math.max(550, overflow / .035);
      const arrival = 1000 + travel;
      const fade = arrival + 2000;
      const reset = fade + 160;
      const total = reset + 180;
      const end = `translateY(${-overflow}px)`;
      animation = content.animate([
        { transform: "translateY(0)", opacity: 1, offset: 0 },
        { transform: "translateY(0)", opacity: 1, offset: 1000 / total },
        { transform: end, opacity: 1, offset: arrival / total },
        { transform: end, opacity: 1, offset: fade / total },
        { transform: end, opacity: 0, offset: (reset - 1) / total },
        { transform: "translateY(0)", opacity: 0, offset: reset / total },
        { transform: "translateY(0)", opacity: 1, offset: 1 },
      ], { duration: total, iterations: Infinity });
    };
    const intersection = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting;
      measure();
    });
    const resize = new ResizeObserver(measure);
    intersection.observe(frame);
    resize.observe(frame);
    resize.observe(content);
    motionPreference.addEventListener("change", measure);
    return () => {
      intersection.disconnect();
      resize.disconnect();
      motionPreference.removeEventListener("change", measure);
      animation?.cancel();
    };
  }, [title]);
  return <span ref={viewport} className="setup-emulation-card-title" title={title}><strong ref={text}>{title}</strong></span>;
}

function ReviewGames({ games, columns, selected, group, coverShape, excluded, grid, focus, gameName, reviewArtwork, toggle, options }: {
  games: EmulationRom[];
  columns: number;
  selected: number;
  group: string;
  coverShape: "square" | "portrait";
  excluded: ReadonlySet<string>;
  grid: RefObject<HTMLUListElement | null>;
  focus: (id: string) => Focus;
  gameName: (game: EmulationRom) => string;
  reviewArtwork?: EmulationPreferences["reviewArtwork"];
  toggle: (id: string) => void;
  options: (game: EmulationRom) => void;
}) {
  const end = useRef<HTMLDivElement>(null);
  const visible = useWindow(games.length, selected, columns, group, end);
  if (group === unassigned) return <>
    <ul className="setup-stores" ref={grid}>
      {games.slice(0, visible).map(game => {
        const id = pathKey(game.path);
        return <FocusRow key={id} title={gameName(game)} focus={focus("game:" + id)} gamePath={game.path}
          note={game.missingParts ? t("Disc files missing") : excluded.has(id) ? t("Do not import") : undefined}
          onClick={() => options(game)} />;
      })}
    </ul>
    <div ref={end} aria-hidden="true" />
  </>;
  return <>
    <ul className="setup-emulation-game-grid" data-cover-shape={coverShape} ref={grid}>
      {games.slice(0, visible).map(game => {
        const id = pathKey(game.path);
        const events = focus("game:" + id);
        const artwork = reviewArtwork?.[id];
        const chosen = coverShape === "square" ? artwork?.square_cover : artwork?.cover;
        const original = game.metadata?.covers ?? [];
        const square = game.metadata?.squareCovers ?? [];
        // The small review tile can show either image intact. Its preview never updates either saved slot.
        const scanned = coverShape === "square" ? [...square, ...original] : [...original, ...square];
        const sources = chosen && !legacyReviewCrop(chosen) ? [chosen, ...scanned.filter(source => source !== chosen)] : scanned;
        return <li key={id}>
          <button type="button" className={"setup-emulation-game-card" + (events.tabIndex === 0 ? " is-focused" : "")}
            role="checkbox" aria-checked={!excluded.has(id)} data-emulation-game={game.path} data-ui-context="" {...events}
            onContextMenu={event => { event.preventDefault(); options(game); }} onClick={() => toggle(id)}>
            <span className="setup-emulation-game-cover" aria-hidden="true">
              <Img key={coverShape} srcs={sources} lazy
                fallback={<CoverPlaceholder game={{ name: gameName(game) }} />} />
              <SetupCheck checked={!excluded.has(id)} />
            </span>
            <ReviewTitle title={game.discNumber
              ? `${gameName(game)} · ${t("Disc {n}", { n: game.discNumber })}` : gameName(game)} />
            {game.missingParts && <span className="setup-emulation-disc-issue">{t("Disc files missing")}</span>}
          </button>
        </li>;
      })}
    </ul>
    <div ref={end} aria-hidden="true" />
  </>;
}

export function SetupEmulation({ onBack, onNext, settingsEntry, searchFolder, onGuideChange }: Props) {
  const present = useIsPresent();
  const offer = useStore((state) => settingsEntry === "offer" ? state.consoleOffer : undefined);
  useEffect(() => {
    useStore.setState(state => ({ emulationSetupCount: (state.emulationSetupCount ?? 0) + 1 }));
    return () => { useStore.setState(state => ({ emulationSetupCount: Math.max(0, (state.emulationSetupCount ?? 1) - 1) })); };
  }, []);
  const addingPlatform = settingsEntry === "platform" || !!offer;
  const saved = useStore((state) => state.settings?.aster?.emulation);
  const coverShape = useStore((state) => state.settings?.aster?.gameCoverShape ?? "portrait");
  const [preferences, setPreferences] = useState(() => ({ ...initialPreferences, ...saved }));
  const [consoles, setConsoles] = useState<EmulationConsole[]>([]);
  const [games, setGames] = useState<EmulationRom[]>([]);
  const [scanError, setScanError] = useState("");
  // Settings can open the review directly after the player approves a search in a known folder.
  const addingConsoles = settingsEntry === "addConsoles";
  const searchWithoutIntro = addingConsoles || !!offer || (settingsEntry === "search" && !!searchFolder);
  const [search, setSearch] = useState<SearchRequest | null>(() => {
    if (addingConsoles) {
      const roots = configuredEmulationRoots(saved, useStore.getState().settings?.aster?.emulatorProfiles);
      return roots.length ? { roots } : null;
    }
    if (offer) return { roots: [offer.folder], platform: offer.platform };
    return settingsEntry === "search" && searchFolder ? { roots: [searchFolder] } : null;
  });
  const [catalogError, setCatalogError] = useState("");
  const [saveError, setSaveError] = useState("");
  const [retry, setRetry] = useState(0);
  const [preparationProgress, setPreparationProgress] = useState<EmulationScanProgress>();
  const [page, setPage] = useState<Page>(searchWithoutIntro ? "scanning" : addingPlatform ? "platform" : "intro");
  const [biosReport, setBiosReport] = useState<BiosFolderReport>();
  const [biosProfiles, setBiosProfiles] = useState<string[]>([]);
  const [biosError, setBiosError] = useState("");
  const [biosFocus, setBiosFocus] = useState("open-bios");
  const biosGeneration = useRef(0);
  useEffect(() => {
    if (page !== "bios") return;
    let live = true;
    const subscription = onBiosFolder((report) => {
      if (!live || !report.folder) return;
      const emulators = report.emulators.filter((row) => biosProfiles.includes(row.profileId));
      if (emulators.length) { setBiosReport({ ...report, emulators }); setBiosError(""); }
    }).catch(() => undefined);
    return () => { live = false; void subscription.then((unlisten) => unlisten?.()); };
  }, [page, biosProfiles]);
  useEffect(() => () => { biosGeneration.current++; }, []);
  const [platformFocus, setPlatformFocus] = useState("");
  const [platform, setPlatform] = useState<EmulationConsole>();
  const platformId = platform?.id ?? offer?.platform;
  useEffect(() => {
    if (offer && !platform) { const found = consoles.find((entry) => entry.id === offer.platform); if (found) setPlatform(found); }
  }, [offer, platform, consoles]);
  const [guidedPlatforms, setGuidedPlatforms] = useState<DiscoveredRomPlatform[]>();
  const [introFocus, setIntroFocus] = useState("folder");
  const [createdRoot, setCreatedRoot] = useState<string>();
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [folderCreationError, setFolderCreationError] = useState("");
  const folderCreation = useRef(0);
  const [romFocus, setRomFocus] = useState("");
  const [romError, setRomError] = useState("");
  const [romBusy, setRomBusy] = useState(false);
  // Andrea (172): checking the chosen games, finding or downloading the emulators, their files and the
  // import all happen on the loading screen of the ROM search, one line saying what Aster is doing.
  const [setupStep, setSetupStep] = useState("");
  const setupFrom = useRef<Page>("consoles");
  const [guide, setGuide] = useState<Awaited<ReturnType<typeof discoverEmulators>>>();
  const romGeneration = useRef(0);
  const graphicsFrom = useRef<Exclude<Page, "graphics">>("intro");
  const searchFrom = useRef<SearchPage>("intro");
  const scanFrom = useRef<SearchPage | "consoles">("intro");
  const lastSearch = useRef<SearchRequest | null>(null);
  const reviewedFolders = useRef<string[]>([]);
  const searchGeneration = useRef(0);
  useEffect(() => () => {
    folderCreation.current++;
    romGeneration.current++;
    searchGeneration.current++;
  }, []);
  const [group, setGroup] = useState(unassigned);
  const [listFocus, setListFocus] = useState("folder");
  const [detailFocus, setDetailFocus] = useState("");
  const [properties, setProperties] = useState<EmulationRom>();
  const [propertiesFocus, setPropertiesFocus] = useState("rename");
  const [artworkKind, setArtworkKind] = useState<ReviewArtworkKind>();
  const [renaming, setRenaming] = useState(false);
  const [associating, setAssociating] = useState(false);
  /** The game whose record is being loaded after its association was corrected. */
  const [loadingAssociation, setLoadingAssociation] = useState<string>();
  const associationAfterConsole = useRef(false);
  const automaticMetadata = useRef(new Map<string, EmulationRom["metadata"]>());
  const [graphicsFocus, setGraphicsFocus] = useState("preset:" + preferences.graphics);
  const [audioOpen, setAudioOpen] = useState(false);
  // The Enhancements step: the HD texture packs there are for the games just imported.
  const [texturePacks, setTexturePacks] = useState<LibraryTexturePack[]>([]);
  const [downloadTextures, setDownloadTextures] = useState(true);
  const [enhancementsFocus, setEnhancementsFocus] = useState("textures");
  const [picking, setPicking] = useState<"folder" | "create" | null>(null);
  const [saving, setSaving] = useState(false);
  const savingNow = useRef(false);
  const saveErrorShown = useRef(false);
  const emulatorDownload = useActivityTransfers(state => Object.entries(state.jobs).find(([id]) => id.startsWith("emulator:"))?.[1].progress);
  const leaving = useRef(false);

  const currentScan = useRef<ReturnType<typeof startEmulationCatalogScan> | null>(null);
  const body = useRef<HTMLDivElement>(null);
  const listViewport = useRef<HTMLDivElement>(null);
  const gameViewport = useRef<HTMLDivElement>(null);
  const gameGrid = useRef<HTMLUListElement>(null);
  const gridColumns = useGridColumns(gameGrid, `${page}:${coverShape}`);
  const reviewColumns = group === unassigned ? 1 : gridColumns;
  const graphicsViewport = useRef<HTMLDivElement>(null);
  const viewport = page === "details" ? gameViewport : page === "graphics" ? graphicsViewport : listViewport;
  const consoleScroll = useRef(0);
  const detailScroll = useRef(0);
  const roots = preferences.roots ?? [];

  // A ROM can outlive its emulator profile. Recover only a recognizable library layout.
  useEffect(() => {
    if (!present || !addingConsoles || search || page !== "scanning") return;
    let active = true;
    const game = useStore.getState().games.find(game => game.emulationPlatform && game.sourceId.startsWith("emu-"));
    const recover = async () => {
      const rom = game && await emulatedGameSettings(game.id).catch(() => undefined);
      if (!active || leaving.current) return;
      const folder = rom?.romPath && folderOf(rom.romPath);
      if (folder && /[\\/]roms(?:[\\/]|$)/i.test(folder)) {
        setSearch({ roots: configuredEmulationRoots(undefined, [{ folder }]) });
      } else setPicking("folder");
    };
    void recover();
    return () => { active = false; };
  }, [addingConsoles, page, present, search]);

  useEffect(() => {
    let active = true;
    void emulationCatalog().then((items) => {
      if (active) {
        setConsoles([...items].sort((a, b) => byConsoleName(a.id, b.id)));
        setCatalogError("");
      }
    }, (error) => {
      if (active) setCatalogError(errorText(error));
    });
    return () => { active = false; };
  }, [retry]);

  useEffect(() => {
    if (!present || !search) return;
    let active = true;
    setPreparationProgress(undefined);
    const generation = searchGeneration.current;
    let ownScan: ReturnType<typeof startEmulationCatalogScan> | null = null;
    const previous = runningSetupScan;
    const isCurrent = () => active && generation === searchGeneration.current && !leaving.current;
    void (async () => {
      if (previous) await previous.result.catch(() => {});
      if (!isCurrent()) return;
      ownScan = startEmulationCatalogScan({ ...search, includeDefaultRoots: false, prepareEmulators: true, onProgress: (progress) => {
        if (isCurrent() && (progress.phase === "scanning" || progress.phase === "emulators" || progress.phase === "metadata" || progress.phase === "artwork")) {
          setPreparationProgress(progress);
        }
      } });
      currentScan.current = ownScan;
      runningSetupScan = ownScan;
      lastSearch.current = search;
      try {
        const result = await ownScan.result;
        if (!isCurrent()) return;
        const errors = [result.cancelled ? t("Could not finish the emulation scan") : "",
          result.truncated ? t("Scan result is partial.") : "",
          result.issues.some(({ kind }) => kind !== "network") ? t("Could not scan some folders.") : "",
          result.issues.some(({ kind }) => kind === "network")
            ? t("Aster can import games from local drives only. Copy the games from the network drive to a local folder.") : "",
          result.emulatorIssues?.length ? t("Some emulator downloads could not finish.") : ""].filter(Boolean);
        // A search that found games shows them even when a folder could not be read:
        // what went wrong is told above the list and «Retry» stays available.
        if (errors.length && (result.cancelled || (!addingConsoles && !result.games.length))) {
          setScanError(errors.join(" "));
          return;
        }
        setCatalogError(errors.join(" "));
        const scannedFolders = result.roots;
        const complete = !result.truncated && !result.issues.length;
        setGames((previous) => {
          const before = new Map(previous.map((game) => [reviewPathKey(game.path), game]));
          const games = new Map(before);
          if (complete) {
            for (const [key, game] of games) {
              if (scannedFolders.some((folder) => inReviewedFolder(game.path, folder)) &&
                  (!search.platform || game.platform === search.platform)) games.delete(key);
            }
          }
          for (const game of result.games) {
            const key = pathKey(game.path);
            const id = reviewPathKey(game.path);
            const assigned = preferences.assignments?.[key];
            const placed = !assigned || game.evidence === "signature" ? game : { ...game, platform: assigned };
            // A match corrected in the review survives a retry of the same folder.
            const association = preferences.associations?.[key];
            const prior = association && before.get(id);
            games.set(id, prior && prior.platform === placed.platform && prior.metadata?.databaseId === association.databaseId
              ? { ...placed, metadata: prior.metadata } : placed);
          }
          return [...games.values()];
        });
        reviewedFolders.current = uniqueEmulationRoots([...reviewedFolders.current, ...scannedFolders]);
        setPreferences((draft) => ({
          ...draft, roots: uniqueEmulationRoots([...(draft.roots ?? []), ...result.roots]),
          reviewedRoots: uniqueEmulationRoots([...(draft.reviewedRoots ?? []), ...result.roots]),
        }));
        // The list opens on the way forward; without it, on the first console found.
        setListFocus("continue");
        setPage("consoles");
      } catch (error) {
        // The update of the library at startup reads the same folders: wait for it instead of showing an error.
        if (isCurrent() && /already running/i.test(String(error)) && search) {
          const again = search;
          window.setTimeout(() => { if (isCurrent()) setSearch({ ...again }); }, 1000);
        } else if (isCurrent()) setScanError(errorText(error) || t("Could not finish the emulation scan"));
      } finally {
        if (currentScan.current === ownScan) currentScan.current = null;
        if (runningSetupScan === ownScan) runningSetupScan = null;
      }
    })();
    return () => {
      active = false;
      ownScan?.cancel();
    };
  }, [present, search]);

  const consoleInfo = useMemo(() => new Map(consoles.map((console) => [console.id, console])), [consoles]);
  const groups = useMemo(() => {
    const index = new Map<string, EmulationRom[]>();
    for (const game of games) {
      if (addingPlatform && game.platform !== platformId) continue;
      const id = game.platform ?? unassigned;
      const matching = index.get(id);
      if (matching) matching.push(game);
      else index.set(id, [game]);
    }
    const unresolved = index.get(unassigned);
    index.delete(unassigned);
    // Request 162: the consoles in alphabetical order of their full names; «To assign» stays last.
    const sorted = Array.from(index, ([id, games]) => ({ id, games })).sort((a, b) => byConsoleName(a.id, b.id));
    return unresolved ? [...sorted, { id: unassigned, games: unresolved }] : sorted;
  }, [games, addingPlatform, platformId]);
  const guideScene = page === "intro" ? "emulation-intro" : page === "scanning" || page === "biosCheck" || page === "consoleSetup" ? "emulation-search"
    : page === "consoles" ? groups.length ? "emulation-consoles" : "emulation-empty"
    : page === "graphics" ? "emulation-graphics" : null;
  const guideShown = !!guide && page !== "consoleSetup";
  // Keep the guide row in the outgoing layout until the last frame of its fade.
  // The audio list opens over the rows: Aster and its row stay, or the whole page slid up under it (Andrea, 16 Dec).
  const reserveGuide = !!(onGuideChange && guideScene && !picking && !guideShown);
  const showGuide = present && reserveGuide;
  // What the search is doing right now, for the line Aster says about it (see setupGuideLines).
  const searchBeat = page === "biosCheck" ? ":bios" : page === "consoleSetup" ? ":setup" : page !== "scanning" ? "" : scanError ? ":error"
    : preparationProgress?.emulator ? (preparationProgress.emulator.count ?? 1) > 1 ? ":emulators" : ":emulator"
    : preparationProgress?.phase === "artwork" ? ":artwork" : preparationProgress?.phase === "metadata" ? ":metadata" : "";
  useEffect(() => { onGuideChange?.(showGuide ? guideScene + searchBeat : null); }, [guideScene, onGuideChange, searchBeat, showGuide]);
  const guideSlot = reserveGuide && <div className="setup-emulation-guide" aria-hidden="true">
    <div className="setup-guide-slot" />
  </div>;
  const excluded = useMemo(() => new Set(preferences.excluded ?? []), [preferences.excluded]);
  const groupGames = groups.find(({ id }) => id === group)?.games ?? [];
  // Makers' full names (request 162) are the same in every language.
  const consoleTitle = (id: string) => hasEmulationConsoleWordmark(id) ? emulationConsoleName(id)
    : id === unassigned ? t("To assign") : t(consoleInfo.get(id)?.name ?? id);
  const checked = (id: string) => preferences.enabled?.[id] !== false;
  const gameName = (game: EmulationRom) => preferences.titles?.[pathKey(game.path)] ?? game.metadata?.title ?? game.name;
  const showProperties = (game: EmulationRom) => {
    detailScroll.current = gameViewport.current?.scrollTop ?? 0;
    setDetailFocus("game:" + pathKey(game.path));
    setProperties(game);
    setPropertiesFocus("rename");
    setPage("properties");
  };
  const currentIssue = catalogError;
  const { emulator: emulatorProgress, artwork: artworkProgress, phase } = preparationProgress ?? {};
  const scanLabel = emulatorProgress ? t("Downloading {emulator}", {
    emulator: emulatorPresets.find(({ id }) => id === emulatorProgress.preset)?.name ?? emulatorProgress.preset,
  }) : t(phase === "artwork" ? "Preparing your game artwork" : phase === "metadata" ? "Identifying your games" : "Scanning");
  // Andrea (33): one bar for the whole search. Finding the games, downloading the emulators, identifying the
  // games and their artwork each take a share of the same bar, which only moves forward: it no longer
  // starts again from zero at every phase.
  const searchShare = useRef({ value: 0, preset: "", index: 0 });
  let searchDone: number | undefined;
  if (!preparationProgress) searchShare.current = { value: 0, preset: "", index: 0 };
  else {
    const share = searchShare.current;
    let target = share.value;
    if (emulatorProgress) {
      if (share.preset && share.preset !== emulatorProgress.preset) share.index += 1;
      share.preset = emulatorProgress.preset;
      const count = Math.max(emulatorProgress.count ?? 1, share.index + 1);
      const part = emulatorProgress.total > 0 ? Math.min(1, emulatorProgress.received / emulatorProgress.total) : 0;
      target = .15 + .35 * (share.index + part) / count;
    } else if (phase === "scanning") target = .02 + .13 * (1 - Math.exp(-(preparationProgress.found || 0) / 150));
    else if (phase === "metadata") target = .52;
    else if (phase === "artwork") target = .6 + .4 * (artworkProgress && artworkProgress.total > 0 ? Math.min(1, artworkProgress.done / artworkProgress.total) : 0);
    share.value = Math.max(share.value, target);
    searchDone = share.value;
  }
  const canRetry = !!lastSearch.current && !!currentIssue;
  const toggleGroup = (id: string) => setPreferences((draft) => ({
    ...draft, enabled: { ...draft.enabled, [id]: draft.enabled?.[id] === false },
  }));
  const toggleGame = (id: string) => setPreferences((draft) => ({
    ...draft, excluded: draft.excluded?.includes(id) ? draft.excluded.filter((entry) => entry !== id) : [...(draft.excluded ?? []), id],
  }));
  const setPreset = (id: EmulationGraphicsPreferences["graphics"]) => setPreferences((draft) =>
    withEmulationGraphicsPreset(draft, id));
  const toggleGraphics = (key: "widescreen" | "crt") => setPreferences((draft) => ({ ...draft, [key]: !draft[key] }));

  const startSearch = (request: SearchRequest) => {
    searchGeneration.current++;
    currentScan.current?.cancel();
    if (page === "intro" || page === "placeFiles" || page === "platformFolder") searchFrom.current = page;
    if (page !== "scanning") scanFrom.current = page === "consoles" ? page : searchFrom.current;
    setScanError("");
    setPreparationProgress(undefined);
    setSearch({ ...request });
    setPage("scanning");
  };
  const stopSearch = () => {
    searchGeneration.current++;
    currentScan.current?.cancel();
    setSearch(null);
    setScanError("");
  };
  const retrySearch = () => {
    setRetry((value) => value + 1);
    if (lastSearch.current) startSearch(lastSearch.current);
  };

  const exit = (next: () => void) => {
    if (leaving.current) return;
    leaving.current = true;
    biosGeneration.current++;
    currentScan.current?.cancel();
    next();
  };
  const cancelRomRequest = () => {
    romGeneration.current++;
    setRomBusy(false);
  };
  const review = (id: string) => {
    consoleScroll.current = viewport.current?.scrollTop ?? 0;
    setListFocus("console:" + id);
    setGroup(id);
    detailScroll.current = 0;
    const first = groups.find((candidate) => candidate.id === id)?.games[0];
    setDetailFocus(first ? "game:" + pathKey(first.path) : "");
    setPage("details");
  };
  const graphics = () => {
    if (page === "graphics") return;
    if (page === "consoles") consoleScroll.current = viewport.current?.scrollTop ?? 0;
    // After the emulator setup this runs from the closure of the loading page: B on Graphics must not go back
    // to that page, where nothing is running any more, but to where the import was started.
    const from = page === "consoleSetup" ? setupFrom.current : page;
    graphicsFrom.current = from === "biosCheck" || from === "graphics" ? "consoles" : from;
    cancelRomRequest();
    stopSearch();
    setGraphicsFocus("preset:" + preferences.graphics);
    setPage("graphics");
  };
  const completeSystemFiles = () => addingPlatform || addingConsoles ? exit(onNext) : graphics();
  const skipSystemFiles = () => { biosGeneration.current++; completeSystemFiles(); };
  const backFromSystemFiles = () => {
    biosGeneration.current++;
    // The offer of one console never showed the list of platforms.
    setPage(addingPlatform && !offer ? "platform" : "consoles");
  };
  const settingsSystemFiles = !!settingsEntry && (page === "bios" || page === "biosCheck");
  const cancellableScan = page === "scanning" && !scanError;
  const shellBlocked = !!settingsEntry && (cancellableScan || page === "consoleSetup" || page === "biosCheck");
  useLayoutEffect(() => {
    if (!shellBlocked) return;
    useStore.setState(state => ({ emulationLoadingCount: (state.emulationLoadingCount ?? 0) + 1 }));
    return () => { useStore.setState(state => ({ emulationLoadingCount: Math.max(0, (state.emulationLoadingCount ?? 1) - 1) })); };
  }, [shellBlocked]);
  const prepareSystemFiles = async (profileIds: string[]) => {
    setGuide(undefined);
    setGuidedPlatforms(undefined);
    if (!profileIds.length) { completeSystemFiles(); return; }
    const generation = ++biosGeneration.current;
    setBiosProfiles(profileIds);
    setBiosReport(undefined);
    setBiosError("");
    setBiosFocus("open-bios");
    setPage("biosCheck");
    try {
      const report = await biosFolderSweep(profileIds);
      if (generation !== biosGeneration.current || leaving.current) return;
      setBiosReport(report);
      if (report.emulators.some((row) => row.missing.length > 0)) setPage("bios");
      else completeSystemFiles();
    } catch (error) {
      if (generation !== biosGeneration.current || leaving.current) return;
      setBiosError(errorText(error));
      setBiosFocus("retry-bios");
      setPage("bios");
    }
  };
  const finish = async (complete: () => unknown = () => exit(onNext)) => {
    if (saving || savingNow.current || leaving.current) return;
    savingNow.current = true;
    saveErrorShown.current = false;
    setSaveError("");
    setSaving(true);
    const previous = useStore.getState().settings?.aster?.emulation;
    const verifiedTitles = { ...previous?.verifiedTitles };
    const reviewCatalog = { ...previous?.reviewCatalog };
    for (const game of games) {
      const key = pathKey(game.path);
      // An association restored to automatic, where nothing automatic is known: what an earlier
      // session saved for it is gone too, or the import would bring the removed match back.
      if (!game.metadata && automaticMetadata.current.has(key) && !preferences.associations?.[key]) {
        delete reviewCatalog[key];
        delete verifiedTitles[key];
        continue;
      }
      if (game.metadata) verifiedTitles[key] = game.metadata.title;
      else if (preferences.assignments?.[key] && reviewCatalog[key]?.console !== game.platform) delete verifiedTitles[key];
      if (game.metadata?.databaseId !== undefined && game.platform && (!preferences.assignments?.[key] || preferences.assignments[key] === game.platform)) {
        const { databaseId, title, year, covers, squareCovers, backgrounds, logos } = game.metadata;
        reviewCatalog[key] = { id: databaseId, console: game.platform, title, year, artwork: { covers, square_covers: squareCovers, backgrounds, logos: logos ?? [] } };
      } else if (reviewCatalog[key] && preferences.assignments?.[key] && preferences.assignments[key] !== reviewCatalog[key].console) {
        delete reviewCatalog[key];
      }
    }
    const next = { ...preferences, verifiedTitles, reviewCatalog, roots: uniqueEmulationRoots([...(previous?.roots ?? []), ...roots]) };
    try {
      await patchAster({ emulation: next });
      await complete();
    } catch (error) {
      const current = useStore.getState().settings;
      if (current?.aster?.emulation === next) {
        useStore.setState({ settings: { ...current, aster: { ...current.aster, emulation: previous } } });
      }
      saveErrorShown.current = true; setSaveError(errorText(error));
    } finally {
      savingNow.current = false; if (!leaving.current) setSaving(false);
    }
  };

  // After the picture step the games are in the Library: if there are HD textures for any of them,
  // the Enhancements step offers them; otherwise setup moves on as before. A lookup that fails
  // never holds the player here.
  const finishGraphics = () => finish(async () => {
    if (settingsEntry) { exit(onNext); return; }
    const packs = await emulationTextureLibrary().catch(() => [] as LibraryTexturePack[]);
    if (leaving.current) return;
    const available = packs.filter((pack) => pack.state === "available");
    if (!available.length) { exit(onNext); return; }
    setTexturePacks(available);
    setEnhancementsFocus("textures");
    setPage("enhancements");
  });
  const finishEnhancements = () => {
    if (downloadTextures && texturePacks.length) void downloadTexturePacks(texturePacks);
    exit(onNext);
  };
  const openFolder = () => setPicking("folder");
  const openFolderCreation = () => {
    if (!creatingFolder) setPicking("create");
  };
  const handleFolderCreation = async (parent: string | null) => {
    setPicking(null);
    if (!parent || creatingFolder) return;
    const request = ++folderCreation.current;
    setCreatingFolder(true);
    setFolderCreationError("");
    try {
      const path = await createEmulationLibrary(parent);
      if (request !== folderCreation.current || leaving.current) return;
      setCreatedRoot(path);
      setPreferences((draft) => ({ ...draft, roots: uniqueEmulationRoots([...(draft.roots ?? []), path]) }));
      setPage("placeFiles");
    } catch (error) {
      if (request === folderCreation.current && !leaving.current) setFolderCreationError(errorText(error));
    } finally {
      if (request === folderCreation.current && !leaving.current) setCreatingFolder(false);
    }
  };
  const scanCreatedFolder = () => {
    if (createdRoot) startSearch({ roots: [createdRoot] });
  };
  const isSelectedForImport = (game: EmulationRom) => !!game.platform && checked(game.platform) &&
    !excluded.has(pathKey(game.path)) && (!addingPlatform || game.platform === platformId);
  const prepareReviewedPlatforms = async () => {
    if (romBusy) return;
    const folders = reviewedFolders.current.toSorted((left, right) => right.length - left.length);
    const savedProfiles = useStore.getState().settings?.aster?.emulatorProfiles ?? [];
    const batches = new Map<string, { platform: string; folder: string; games: EmulationRom[] }>();
    let incomplete = false;
    for (const game of games) {
      if (!game.platform || !isSelectedForImport(game)) continue;
      if (game.missingParts) {
        incomplete = true;
        continue;
      }
      const path = pathKey(game.path);
      const containsGame = (folder: string) => inReviewedFolder(game.path, folder);
      const console = consoles.find(({ id }) => id === game.platform);
      const savedFolder = savedProfiles.filter((profile) => profile.platform ? profile.platform === game.platform :
        !!console && [console.defaultEmulator, console.legacyPreset, ...console.alternatives].includes(profile.preset))
        .map((profile) => profile.discoveredFolder ?? profile.folder ?? "")
        .filter((folder) => folder && containsGame(folder)).toSorted((left, right) => right.length - left.length)[0];
      const root = folders.find(containsGame);
      const aliases = new Set([game.platform, ...(console?.aliases ?? [])].map((alias) => alias.toLowerCase()));
      let namedFolder = folderOf(game.path);
      while (namedFolder && root && pathKey(namedFolder).startsWith(pathKey(root) + "\\") &&
        !aliases.has(pathKey(namedFolder).split("\\").at(-1) ?? "")) namedFolder = folderOf(namedFolder);
      const vitaApp = game.platform === "vita" && path.endsWith("\\eboot.bin") ? folderOf(folderOf(game.path)) : undefined;
      const installedFolder = vitaApp && pathKey(vitaApp).endsWith("\\ux0\\app") ? vitaApp : undefined;
      const folder = installedFolder ?? savedFolder ?? (namedFolder || root || folderOf(game.path));
      const key = `${game.platform}|${pathKey(folder)}`;
      const batch = batches.get(key);
      if (batch) batch.games.push(game);
      else batches.set(key, { platform: game.platform, folder, games: [game] });
    }
    if (!batches.size) {
      if (incomplete) setRomError(t("This game is missing one or more files"));
      else if (addingConsoles) exit(onNext);
      else if (!addingPlatform) graphics();
      return;
    }
    const request = ++romGeneration.current;
    setRomBusy(true);
    setRomError("");
    setupFrom.current = page;
    setSetupStep(t("Scanning"));
    setPage("consoleSetup");
    try {
      const sources: DiscoveredRomPlatform[] = [];
      let firstError = "";
      for (const { platform: console, folder, games: selected } of batches.values()) {
        for (const [index, game] of selected.entries()) {
          if (request !== romGeneration.current || leaving.current) return;
          const inspected = await inspectEmulationRom(game.path, console).catch((error) => {
            firstError ||= errorText(error);
            return undefined;
          });
          if (!inspected?.platform || inspected.console !== console || inspected.missingParts) {
            incomplete = true;
            continue;
          }
          const paths = selected.slice(index).map((game) => game.path);
          const extensions = [...new Set(paths.map((path) => path.slice(path.lastIndexOf(".") + 1).toLowerCase()))];
          const inspectedFolder = inspected.platform.folder;
          const sourceFolder = console === "switch" && paths.every(path => pathKey(path).startsWith(pathKey(inspectedFolder) + "\\"))
            ? inspectedFolder : folder;
          sources.push({ ...inspected.platform, folder: sourceFolder, count: paths.length, paths, extensions });
          break;
        }
      }
      if (request !== romGeneration.current || leaving.current) return;
      if (!sources.length) {
        setPage(setupFrom.current);
        setRomError(firstError || t("Could not prepare the selected games for import."));
        return;
      }
      // Andrea (171): a game Aster cannot use (a disc file missing, a file that isn't that console's) is
      // already marked in the review and simply stays out of the import; the rest goes ahead on its own.
      // A sentence saying «some games are not ready» asked him to act without telling him what to do.
      if (incomplete) api.log("info", `[ui] emulation import: skipped selected games that cannot be used${firstError ? `: ${firstError}` : ""}`);
      setSetupStep(t("Detecting emulator…"));
      const discovery = await discoverEmulators();
      if (request !== romGeneration.current || leaving.current) return;
      let started = false;
      await finish(() => {
        if (request !== romGeneration.current || leaving.current) return;
        setGuidedPlatforms(sources);
        setGuide(discovery);
        started = true;
      });
      // A save that failed (its error is shown on the list) used to leave an endless loading page.
      if (!started && request === romGeneration.current && !leaving.current) {
        setPage(setupFrom.current);
        // The save's own error is already on the page: a second one beside it said nothing more.
        if (!saveErrorShown.current) setRomError(t("Could not prepare the selected games for import."));
      }
    } catch (error) {
      if (request === romGeneration.current && !leaving.current) {
        setPage(setupFrom.current);
        setRomError(errorText(error));
      }
    } finally {
      if (request === romGeneration.current && !leaving.current) setRomBusy(false);
    }
  };
  const nextAfterReview = () => { void prepareReviewedPlatforms(); };
  const assignRomConsole = (consoleId: string) => {
    if (!properties || !consoleInfo.has(consoleId)) return;
    const key = pathKey(properties.path);
    const changed = properties.platform !== consoleId;
    if (changed) automaticMetadata.current.delete(key);
    const assigned = { ...properties, platform: consoleId, metadata: changed ? undefined : properties.metadata };
    setGames((items) => items.map((game) => pathKey(game.path) === key ? assigned : game));
    setPreferences((draft) => {
      const associations = { ...draft.associations };
      if (changed) delete associations[key];
      return { ...draft, assignments: { ...draft.assignments, [key]: consoleId }, associations };
    });
    setGroup(consoleId);
    setListFocus("console:" + consoleId);
    setDetailFocus("game:" + key);
    detailScroll.current = 0;
    setProperties(assigned);
    setPropertiesFocus(associationAfterConsole.current ? "associate" : "assign");
    setPage("properties");
    if (associationAfterConsole.current) {
      associationAfterConsole.current = false;
      setAssociating(true);
    }
  };
  const assignConsole = () => {
    if (!properties || !consoles.length || romBusy) return;
    setRomError("");
    setRomFocus(properties.platform ?? properties.candidates.find((id) => consoleInfo.has(id)) ?? consoles[0].id);
    setPage("romConsole");
  };
  const openAssociation = () => {
    if (!properties) return;
    setPropertiesFocus("associate");
    if (properties.platform) setAssociating(true);
    else if (consoles.length) {
      associationAfterConsole.current = true;
      assignConsole();
    }
  };
  const pickAssociation = (choice: GameAssociation | null) => {
    if (!properties?.platform) return;
    const key = pathKey(properties.path);
    const platform = properties.platform;
    const databaseId = Number(choice?.key);
    if (choice && (!Number.isSafeInteger(databaseId) || databaseId <= 0)) return;
    if (!automaticMetadata.current.has(key)) {
      automaticMetadata.current.set(key, preferences.associations?.[key] ? undefined : properties.metadata);
    }
    const metadata = choice ? { title: choice.title, databaseId, year: choice.year, covers: [], backgrounds: [], logos: [] }
      : automaticMetadata.current.get(key);
    const reviewed = { ...properties, metadata };
    setGames(items => items.map(game => pathKey(game.path) === key ? reviewed : game));
    setProperties(reviewed);
    setPreferences(draft => {
      const associations = { ...draft.associations };
      if (choice) associations[key] = { platform, databaseId };
      else delete associations[key];
      return { ...draft, associations };
    });
    setAssociating(false);
    if (!choice) return;
    // The picker only knows the title and a cover. Everything else the catalog has for this game (year,
    // developer, publisher, the four pictures) is loaded now, as for a game matched on its own.
    setLoadingAssociation(key);
    void emulationAssociationMetadata(platform, databaseId, properties.region).then((full) => {
      // Only while this is still the association chosen for the game: another pick, or the automatic one, wins.
      const current = (game: EmulationRom) => pathKey(game.path) === key && game.platform === platform && game.metadata?.databaseId === databaseId;
      const merged = (game: EmulationRom) => ({ ...game, metadata: full });
      setGames(items => items.map(game => current(game) ? merged(game) : game));
      setProperties(item => item && current(item) ? merged(item) : item);
    }).catch(() => undefined).finally(() => setLoadingAssociation(value => value === key ? undefined : value));
  };
  const introChoices = [
    { id: "folder", icon: "folder", label: "I already have an emulation folder set up", detail: "If you set it up with EmuDeck or your own emulators, select it here.", run: openFolder },
    { id: "prepare", icon: "gamepad", label: "I don't have an emulation folder set up yet", detail: "Let's set it up together.", run: () => setPage("prepare") },
  ] as const;
  const introControls: Controls[] = [
    ...introChoices,
    { id: "continue", run: graphics },
  ];
  // Only a console the file itself names (its signature) is final: one taken from the folder or the
  // extension can be wrong (a PS1 .chd in roms\ps2), so it can be changed as the backend allows.
  const canAssign = !!properties && consoles.length > 0 && (!properties.platform || properties.evidence !== "signature"
    || !!preferences.assignments?.[pathKey(properties.path)]);
  const romControls: Controls[] = consoles.map(({ id }) => ({
    id, run: () => assignRomConsole(id),
  }));
  const groupControls: Controls[] = groups.map(({ id }) => ({
    id: "console:" + id,
    run: id === unassigned ? () => review(id) : () => toggleGroup(id),
    review: () => review(id),
  }));
  const reviewNext = !addingPlatform || games.some(isSelectedForImport) ? [{ id: "continue", run: nextAfterReview }] : [];
  const listControls: Controls[] = [
    ...groupControls, { id: "folder", run: openFolder },
    ...(canRetry ? [{ id: "retry", run: retrySearch }] : []),
    ...reviewNext,
  ];
  const detailControls: Controls[] = groupGames.map((game) => ({
    id: "game:" + pathKey(game.path),
    run: group === unassigned ? () => showProperties(game) : () => toggleGame(pathKey(game.path)),
  }));
  const toggleReviewImport = () => { if (properties) toggleGame(pathKey(properties.path)); };
  const graphicsControls: Controls[] = [
    ...EMULATION_GRAPHICS_PRESETS.map(({ id }) => ({ id: "preset:" + id, run: () => setPreset(id) })),
    ...EMULATION_GRAPHICS_OPTIONS.map(({ id }) => ({ id, run: () => toggleGraphics(id) })),
    { id: "audio-layout", run: () => setAudioOpen(true) },
    { id: "continue", run: () => { void finishGraphics(); } },
  ];
  const biosControls: Controls[] = [
    ...(biosReport?.folder ? [{ id: "open-bios", run: () => { void openBiosFolder().catch((error) => setBiosError(errorText(error))); } }] : []),
    ...(biosError ? [{ id: "retry-bios", run: () => void prepareSystemFiles(biosProfiles) }] : []),
    { id: "continue", run: completeSystemFiles },
  ];
  const enhancementsControls: Controls[] = [
    { id: "textures", run: () => setDownloadTextures((value) => !value) },
    { id: "continue", run: finishEnhancements },
  ];
  const panelControls: Record<Page,[Controls[], string, (id: string) => void]> = {
    intro: [introControls, introFocus, setIntroFocus],
    platform: [consoles.map((console) => ({ id: console.id, run: () => { setPlatform(console); setPage("platformFolder"); } })), platformFocus, setPlatformFocus],
    platformFolder: [[{ id: "folder", run: openFolder }], "folder", () => {}],
    prepare: [[{ id: "create-folder", run: creatingFolder ? undefined : openFolderCreation }], "create-folder", () => {}],
    placeFiles: [[{ id: "scan-created-folder", run: scanCreatedFolder }], "scan-created-folder", () => {}],
    romConsole: [romControls, romFocus, setRomFocus],
    scanning: [[], "", () => {}],
    consoles: [listControls, listFocus, setListFocus],
    details: [[...detailControls, ...reviewNext], detailFocus, setDetailFocus],
    properties: [[{ id: "rename", run: () => setRenaming(true) }, { id: "associate", run: openAssociation },
      ...(canAssign ? [{ id: "assign", run: assignConsole }] : []),
      { id: "exclude", run: toggleReviewImport },
      ...(Object.keys(artworkSlots) as ReviewArtworkKind[]).map((kind) => ({ id: "artwork:" + kind, run: () => setArtworkKind(kind) }))],
    propertiesFocus, setPropertiesFocus],
    biosCheck: [[], "", () => {}],
    consoleSetup: [[], "", () => {}],
    bios: [biosControls, biosFocus, setBiosFocus],
    graphics: [graphicsControls, graphicsFocus, setGraphicsFocus],
    enhancements: [enhancementsControls, enhancementsFocus, setEnhancementsFocus],
  };
  const [controls, selected, setFocus] = panelControls[page];
  const activeIndex = Math.max(0, controls.findIndex(({ id }) => id === selected));
  const active = controls[activeIndex];
  const focus = (id: string): Focus => ({
    "data-emulation-focus": id, onFocus: () => {
      setFocus(id);
    }, tabIndex: active?.id === id ? 0 : -1,
  });

  useLayoutEffect(() => {
    if (page === "consoles" && listViewport.current) listViewport.current.scrollTo({ top: consoleScroll.current, behavior: "instant" });
    if (page === "details" && gameViewport.current) gameViewport.current.scrollTo({ top: detailScroll.current, behavior: "instant" });
  }, [page]);
  useLayoutEffect(() => {
    if (!present || picking || guideShown || audioOpen || renaming || artworkKind || associating) return;
    const panels = body.current?.querySelectorAll<HTMLElement>("[data-emulation-screen]");
    for (const panel of panels ?? []) {
      panel.inert = panel.dataset.emulationScreen !== page;
      if (!panel.inert && active?.id) {
        panel.querySelector<HTMLElement>('[data-emulation-focus="' + CSS.escape(active.id) + '"]')?.focus({ preventScroll: true });
      }
    }
  }, [active?.id, page, picking, guide, present, audioOpen, renaming, artworkKind, associating]);
  useScrollFocus(viewport, active?.id, { enabled: present && !picking && !guideShown && !audioOpen && !artworkKind && page !== "intro" && page !== "prepare" });

  const loadFolder = (path: string | null) => {
    setPicking(null);
    if (!path) {
      if (addingConsoles && page === "scanning") exit(onBack);
      return;
    }
    startSearch({ roots: [path], platform: addingPlatform ? platformId : undefined });
  };

  const priority = Layer.setup + 1;
  useInput((action, repeat) => {
    if (saving || leaving.current) return "silent";
    if (page === "scanning") {
      // B always leaves a search, even one still running: nobody should be held on this screen.
      if (scanError && action === "a" && !repeat) return retrySearch();
      if (action !== "b" || repeat) return "silent";
      stopSearch();
      // Opened straight on the search from the Settings: there is no introduction to go back to.
      if (searchWithoutIntro && scanFrom.current === "intro") exit(onBack);
      else setPage(scanFrom.current);
      return;
    }
    if (action === "b") {
      if (repeat) return "silent";
      cancelRomRequest();
      if (page === "intro" || page === "platform") exit(onBack);
      else if (page === "platformFolder") setPage("platform");
      else if (page === "prepare") {
        folderCreation.current++;
        setCreatingFolder(false);
        setPage("intro");
      }
      else if (page === "placeFiles") setPage("prepare");
      else if (page === "romConsole") { associationAfterConsole.current = false; setPage("properties"); }
      else if (page === "consoles") {
        stopSearch();
        if (searchWithoutIntro && searchFrom.current === "intro") exit(onBack);
        else setPage(searchFrom.current);
      }
      else if (page === "details") setPage("consoles");
      else if (page === "properties") { setProperties(undefined); setPage("details"); }
      else if (page === "bios" || page === "biosCheck") backFromSystemFiles();
      else if (page === "consoleSetup") {
        // The games are being checked: B stops that and goes back. Once the emulators are being set up,
        // files are being downloaded and imported, so B waits for them as the separate screen did.
        if (guide) return "silent";
        // Without this the check went on behind the list and then opened the emulator setup by itself.
        romGeneration.current++;
        setRomBusy(false);
        setPage(setupFrom.current);
      }
      else if (page === "enhancements") setPage("graphics");
      else setPage(graphicsFrom.current);
      return;
    }
    if (action === "y" && (page === "bios" || page === "biosCheck")) {
      if (repeat) return "silent";
      return skipSystemFiles();
    }
    if (action === "y" && page === "consoleSetup") return "silent";
    // On the pages where games are renamed, matched or left out, Skip would throw that work away with one press.
    if (action === "y" && !settingsEntry && page !== "details" && page !== "properties" && page !== "romConsole") return repeat ? "silent" : exit(onNext);
    if (action === "menu" && page === "details" && !repeat) {
      const game = groupGames[activeIndex];
      return game ? showProperties(game) : "edge";
    }
    if (action === "x" && page === "consoles") return active?.review ? active.review() : "edge";
    if (action === "a") return repeat ? "silent" : active?.run ? active.run() : "edge";
    if (action === "up" || action === "left" || action === "down" || action === "right") {
      if (page === "properties" && active) {
        const neighbors: Record<string, Partial<Record<typeof action, string>>> = {
          rename: { right: "artwork:square", down: "associate" },
          associate: { up: "rename", down: canAssign ? "assign" : "exclude", right: "artwork:square" },
          assign: { up: "associate", down: "exclude", right: "artwork:landscape" },
          exclude: { up: canAssign ? "assign" : "associate", right: "artwork:landscape" },
          "artwork:square": { left: "rename", right: "artwork:portrait", down: "artwork:landscape" },
          "artwork:portrait": { left: "artwork:square", down: "artwork:logo" },
          "artwork:landscape": { left: canAssign ? "assign" : "rename", right: "artwork:logo", up: "artwork:square" },
          "artwork:logo": { left: "artwork:landscape", up: "artwork:portrait" },
        };
        const next = neighbors[active.id]?.[action];
        return next && controls.some(({ id }) => id === next) ? setFocus(next) : "edge";
      }
      if (page === "details") {
        const length = detailControls.length;
        const column = activeIndex % reviewColumns;
        if (activeIndex === length) {
          return length && (action === "up" || action === "left") ? setFocus(detailControls[length - 1].id) : "edge";
        }
        let next = -1;
        if (action === "left" && column > 0) next = activeIndex - 1;
        if (action === "right" && column < reviewColumns - 1 && activeIndex + 1 < length) next = activeIndex + 1;
        if (action === "up" && activeIndex >= reviewColumns) next = activeIndex - reviewColumns;
        if (action === "down") {
          const lastRow = Math.floor((length - 1) / reviewColumns);
          next = Math.floor(activeIndex / reviewColumns) === lastRow ? length : Math.min(activeIndex + reviewColumns, length - 1);
        }
        // «Continue» is not there when nothing is selected: the last row is then the edge.
        const target = next < 0 ? undefined : controls[next];
        return target ? setFocus(target.id) : "edge";
      }
      const candidate = controls[activeIndex + (action === "down" || action === "right" ? 1 : -1)];
      return candidate ? setFocus(candidate.id) : "edge";
    }
    return "silent";
  }, priority, present && !picking && !guideShown && !audioOpen && !renaming && !artworkKind && !associating && !settingsSystemFiles);

  // While the emulators are downloaded and set up B waits for them, so it isn't offered.
  const hints: Hint[] = page === "consoleSetup" && guide ? [] : [["b", cancellableScan ? "Cancel" : "Back"]];
  if ((!settingsEntry && page !== "scanning" && page !== "consoleSetup" && page !== "details" && page !== "properties" && page !== "romConsole")
    || page === "bios" || page === "biosCheck") hints.push(["y", "Skip"]);
  if (active?.run) hints.push(["a", "Select"]);
  if (page === "scanning" && scanError) hints.push(["a", "Retry"]);
  if (page === "consoles" && active?.review) hints.push(["x", "Review console"]);
  if (page === "details" && activeIndex < groupGames.length) hints.push(["menu", "Game options"]);
  useHints(hints, priority, present && !picking && !guideShown && !saving && !audioOpen && !renaming && !artworkKind && !associating && !settingsSystemFiles);

  const continueControl = controls.find(({ id }) => id === "continue");
  const continueAction = continueControl && <SetupAction data-emulation-action="continue" {...focus("continue")} focused={active?.id === "continue"}
    onClick={continueControl.run}>{t("Continue")}</SetupAction>;
  const [beforeFolder, afterFolder] = t("Now that your {folder} folder has been created, put your ROM files in the folder for the corresponding console.").split("{folder}");
  const emptyFolder = !groups.length ? lastSearch.current?.roots.at(-1) : undefined;
  const reviewArtwork = properties ? preferences.reviewArtwork?.[pathKey(properties.path)] : undefined;
  const reviewSources = { square: properties?.metadata?.squareCovers ?? [], portrait: properties?.metadata?.covers ?? [],
    landscape: properties?.metadata?.backgrounds ?? [], logo: properties?.metadata?.logos ?? [] };
  const reviewedArtwork = (kind: ReviewArtworkKind) => {
    const choice = reviewArtwork?.[artworkSlots[kind]];
    return choice && ((kind !== "portrait" && kind !== "square") || !legacyReviewCrop(choice)) ? choice : undefined;
  };
  const artworkGame: Game | undefined = properties ? {
    id: `review:${pathKey(properties.path)}`, source: "custom", sourceId: "", name: gameName(properties),
    emulationPlatform: properties.platform,
    art: { cover: reviewSources.portrait, squareCover: reviewSources.square, hero: reviewSources.landscape, logo: reviewSources.logo, icon: [] },
    playtimeMinutes: 0, favorite: false, hidden: false, installed: false,
  } : undefined;

  return <div ref={body} className="setup-emulation" data-emulation-page={page}>
    {picking === "folder" && <FolderPicker embedded initial={roots.at(-1)} title={t("Choose your game folder")}
      footerNote={t("Choose a folder with your console games.")} onDone={loadFolder} active={present} />}
    {picking === "create" && <FolderPicker embedded cancelDirect initial={createdRoot && folderOf(createdRoot)}
      title={t("Choose where to create your emulation folder")}
      footerNote={t("Aster will create an Emulation folder in this location.")}
      onDone={(path) => { void handleFolderCreation(path); }} active={present} />}
    {guide && guidedPlatforms && <GuidedEmulationSetup chosen platforms={guidedPlatforms} emulators={guide.emulators}
      preparationWarning={romError} background={page === "consoleSetup"} onStep={setSetupStep}
      onAttention={() => setPage(setupFrom.current)}
      biosSourceFolder={emulationBiosSource(guide.biosFolders ?? [], [...roots, ...(guide.emulationRoots ?? [])], guidedPlatforms[0]?.folder)}
      persist={persistEmulatorProfiles} onClose={() => { setGuide(undefined); setGuidedPlatforms(undefined); }}
      onChooseAnotherConsole={addingPlatform && !offer ? () => { setGuide(undefined); setGuidedPlatforms(undefined); setPage("platform"); } : undefined}
      onFinish={(ids) => { void prepareSystemFiles(ids); }} />}
    <div className="setup-emulation-pages" hidden={!!(picking || guideShown)} inert={renaming || !!artworkKind || associating}>
    <AnimatePresence initial={false}>
      <motion.div key={page === "biosCheck" || page === "scanning" || page === "consoleSetup" ? "emulation-loading" : page} className="setup-emulation-content" data-emulation-screen={page} hidden={!!(picking || guideShown)}
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: screenEntryDuration, ease }}>
      {settingsSystemFiles ? <SettingsSystemFiles
        title={setupTitle(settingsEntry)}
        report={biosReport} issue={biosError} checking={page === "biosCheck"} active={present}
        onOpenFolder={() => { void openBiosFolder().catch((error) => setBiosError(errorText(error))); }}
        onRetry={() => { void prepareSystemFiles(biosProfiles); }} onContinue={skipSystemFiles} onBack={backFromSystemFiles} />
      : page === "platform" ? <>
        <header className="setup-head setup-emulation-heading"><h1 className="setup-title">{t("Add an emulation platform")}</h1></header>
        <SetupScroll viewportRef={listViewport} frameClassName="setup-emulation-scroll" label={t("Choose a console")}>
          <ul className="setup-stores">{consoles.map((console, index) => <FocusRow key={console.id} title={consoleTitle(console.id)}
            focus={focus(console.id)} onClick={controls[index].run} />)}</ul>
        </SetupScroll>
        {catalogError && <p className="setup-emulation-issue" role="status">{catalogError}</p>}
      </> : page === "platformFolder" && platform ? <>
        <header className="setup-head setup-emulation-heading">
          <h1 className="setup-title">{hasEmulationConsoleWordmark(platform.id)
            ? <EmulationConsoleMark consoleId={platform.id} /> : t(platform.name)}</h1>
          <p>{t("Choose a folder with your console games.")}</p>
        </header>
        <ul className="setup-stores"><FocusRow title={t("Choose your game folder")} icon={<FolderIcon />}
          focus={focus("folder")} onClick={openFolder} /></ul>
      </> : page === "intro" || page === "prepare" ? <>
        <div className="setup-emulation-intro">
          <div className="setup-emulation-intro-copy">
            {guideSlot}
            <header className="setup-head">
              <h1 className="setup-title">{t(page === "intro" ? "Your games through emulation" : "Create your emulation folder")}</h1>
              {page === "prepare" && <p>{t("Choose where to keep your console games and BIOS files.")}</p>}
            </header>
            {page === "intro" ? <div className="setup-emulation-intro-choices">
              {introChoices.map(({ id, icon, label, detail, run }) => <button key={id} type="button" {...focus(id)}
                className={`aster-row setup-emulation-intro-choice${active?.id === id ? " is-focused" : ""}`} data-emulation-action={id} onClick={run}>
                <AsterIcon name={icon} /><span><strong>{t(label)}</strong><small>{t(detail)}</small></span>
              </button>)}
            </div> : <div className="setup-emulation-intro-choices">
              <button type="button" {...focus("create-folder")} className="aster-row setup-emulation-intro-choice is-focused"
                data-emulation-action="create-folder" aria-busy={creatingFolder} aria-disabled={creatingFolder || undefined} onClick={openFolderCreation}><FolderIcon />
                <span><strong>{t("Choose location")}</strong></span></button>
              {creatingFolder && <AsterLoader label={t("Creating your emulation folder")} />}
              {folderCreationError && <p className="setup-emulation-issue" role="status">{folderCreationError}</p>}
            </div>}
            <div className="setup-emulation-intro-actions">{continueAction}</div>
          </div>
          <EmulationCrtArt />
        </div>
      </> : page === "placeFiles" && createdRoot ? <>
        <div className="setup-emulation-intro setup-emulation-placement">
          <div className="setup-emulation-intro-copy">
            <header className="setup-head">
              <h1 className="setup-title">{t("Put your games in the right folder")}</h1>
              <p>{beforeFolder}<strong>Emulation</strong>{afterFolder}</p>
              <p className="setup-emulation-empty-path"><code>{createdRoot}</code></p>
              <p>{t("Put any BIOS files from your consoles in bios. When you have copied your files, start the scan.")}</p>
            </header>
            <div className="setup-emulation-intro-actions">
              <SetupAction {...focus("scan-created-folder")} data-emulation-action="scan-created-folder" focused
                onClick={scanCreatedFolder}>{t("Continue")}</SetupAction>
            </div>
          </div>
          <EmulationFolderTree path={createdRoot} />
        </div>
      </> : page === "bios" ? <EmulationSystemFiles report={biosReport} issue={biosError} viewportRef={listViewport} actions={<>
        {biosReport?.folder && <SetupAction {...focus("open-bios")} focused={active?.id === "open-bios"}
          onClick={biosControls.find(({ id }) => id === "open-bios")?.run}>{t("Open the BIOS folder")}</SetupAction>}
        {biosError && <SetupAction {...focus("retry-bios")} focused={active?.id === "retry-bios"}
          onClick={biosControls.find(({ id }) => id === "retry-bios")?.run}>{t("Check BIOS and firmware again")}</SetupAction>}
        {continueAction}
      </>} /> : page === "romConsole" ? <>
        <header className="setup-head setup-emulation-heading">
          <div><h1 className="setup-title">{t("Which console is this ROM for?")}</h1>
            <p>{properties && gameName(properties)}</p></div>
        </header>
        <SetupScroll viewportRef={listViewport} frameClassName="setup-emulation-scroll" label={t("Choose a console")}>
          <ul className="setup-stores">
            {romControls.map(({ id, run }) => <FocusRow key={id} title={consoleTitle(id)} focus={focus(id)} onClick={run} />)}
          </ul>
        </SetupScroll>
        {romBusy && <AsterLoader label={t("Scanning")} />}
        {romError && <p className="setup-emulation-issue" role="status">{romError}</p>}
      </> : page === "scanning" || page === "biosCheck" || page === "consoleSetup" ? (
      // One screen and one bar for everything Aster does by itself: the search, then (after the games are
      // chosen) the emulators and the BIOS. The pages follow each other without the bar being drawn again.
      <div className="setup-emulation-scan">
        {/* Aster is already here, busy with the discs: the bubble is its own, so the guide lends only its words. */}
        <div className="setup-emulation-scan-art">
          {showGuide && <div className="setup-guide-slot is-scan" aria-hidden="true" />}
          <EmulationIntroArt still={page === "scanning" && !!scanError} />
        </div>
        <div className="setup-emulation-scan-copy">
          <h1 className="setup-title">{t(page === "biosCheck" ? "Preparing BIOS and firmware" : "Your games through emulation")}</h1>
          {page === "scanning" && scanError ? <div className="batch-dialog-bar" aria-hidden="true" />
            : <AsterProgress label={page === "biosCheck" ? t("Preparing BIOS and firmware") : page === "consoleSetup" ? setupStep : scanLabel}
              value={page === "scanning" ? searchDone : page === "consoleSetup" ? emulatorDownload?.done : undefined}
              total={page === "scanning" && searchDone !== undefined ? 1 : page === "consoleSetup" ? emulatorDownload?.total : undefined} />}
          {page === "scanning" && <p className="setup-emulation-scan-status" role="status">{scanError || scanLabel}</p>}
          {page === "consoleSetup" && <p className="setup-emulation-scan-status" role="status">{setupStep}</p>}
          {page === "scanning" && scanError && <SetupAction focused onClick={retrySearch}>{t("Retry")}</SetupAction>}
        </div>
      </div>
      ) : page === "consoles" ? <>
        {guideSlot}
        <header className="setup-head setup-emulation-heading">
          <div><h1 className="setup-title">{t("Your console games")}</h1>
            <div className="setup-emulation-progress" aria-live="polite">
              {groups.length > 0 ? t("Choose the consoles to include.")
                : emptyFolder ? t("No console games in this folder.") : t("No console games found. Choose another folder or continue.")}
              {emptyFolder && <p className="setup-emulation-empty-path">{emptyFolder}</p>}
              {(currentIssue || romError || saveError) && <p className="setup-emulation-issue" role="status">{[currentIssue, romError, saveError].filter(Boolean).join(" ")}</p>}
            </div>
          </div>
        </header>
        <SetupScroll viewportRef={listViewport} frameClassName="setup-emulation-scroll" label={t("Your console games")}>
          <ul className="setup-stores">
            <AnimatePresence initial={false}>
              {groups.map(({ id, games: list }, index) =>
                <FocusRow key={id} consoleId={id} title={consoleTitle(id)}
                  count={gameCount(list.length)}
                  checked={id === unassigned ? undefined : checked(id)}
                  onClick={groupControls[index]?.run} review={id !== unassigned ? groupControls[index]?.review : undefined}
                  focus={focus("console:" + id)} />)}
            </AnimatePresence>
            <FocusRow folder title={t(emptyFolder ? "Choose another folder" : "Add a folder")} icon={<FolderIcon />} onClick={openFolder} focus={focus("folder")} />
          </ul>
        </SetupScroll>
        <div className="setup-actions setup-emulation-actions">
          {canRetry && <SetupAction data-emulation-action="retry" {...focus("retry")} focused={active?.id === "retry"}
            onClick={retrySearch}>{t("Retry")}</SetupAction>}
          {continueAction}
        </div>
      </> : page === "details" ? <>
        <header className="setup-head setup-emulation-heading"><h1 className="setup-title">
          {hasEmulationConsoleWordmark(group) ? <EmulationConsoleMark consoleId={group} /> : consoleTitle(group)}
        </h1></header>
        {(romError || saveError) && <p className="setup-emulation-issue" role="alert">{romError || saveError}</p>}
        <SetupScroll viewportRef={gameViewport} frameClassName="setup-emulation-scroll" label={consoleTitle(group)}>
          <ReviewGames games={groupGames} columns={reviewColumns} selected={activeIndex} group={group} coverShape={coverShape}
            excluded={excluded} grid={gameGrid} focus={focus} gameName={gameName} reviewArtwork={preferences.reviewArtwork}
            toggle={toggleGame} options={showProperties} />
        </SetupScroll>
        <div className="setup-actions setup-emulation-actions">{continueAction}</div>
      </> : page === "properties" && properties ? <>
        <header className="setup-head setup-emulation-heading">
          <div><h1 className="setup-title">{gameName(properties)}</h1><p>{t("Game options")}</p>
            {properties.missingParts && <p className="setup-emulation-issue">{t("This game is missing one or more files")}</p>}</div>
        </header>
        <SetupScroll viewportRef={listViewport} frameClassName="is-panel-list setup-emulation-property-scroll" label={t("Game options")}>
        <div className="setup-emulation-property-body">
          <div className="setup-emulation-property-info">
            <dl className="setup-emulation-game-properties">
              <div><dt>{t("Console")}</dt><dd>{consoleTitle(properties.platform ?? unassigned)}</dd></div>
              {properties.region && <div><dt>{t("Region")}</dt><dd>{properties.region}</dd></div>}
              {properties.serial && <div><dt>{t("Game serial")}</dt><dd>{properties.serial}</dd></div>}
              {properties.metadata?.year && <div><dt>{t("Game release year")}</dt><dd>{properties.metadata.year}</dd></div>}
              {properties.metadata?.developer && <div><dt>{t("Game developer")}</dt><dd>{properties.metadata.developer}</dd></div>}
              {properties.metadata?.publisher && <div><dt>{t("Game publisher")}</dt><dd>{properties.metadata.publisher}</dd></div>}
              <div><dt>{t("File")}</dt><dd>{properties.discNumber && `${t("Disc {n}", { n: properties.discNumber })} · `}
                {properties.path.split(/[/\\]/).at(-1)}</dd></div>
            </dl>
            <div className="setup-emulation-property-actions">
              <SetupAction {...focus("rename")} focused={active?.id === "rename"} onClick={() => setRenaming(true)}>{t("Rename")}</SetupAction>
              <SetupAction {...focus("associate")} focused={active?.id === "associate"} onClick={openAssociation}>{t("Correct association")}</SetupAction>
              {canAssign && <SetupAction {...focus("assign")} focused={active?.id === "assign"} onClick={assignConsole}>{t("Choose a console")}</SetupAction>}
              <SetupAction {...focus("exclude")} focused={active?.id === "exclude"} onClick={toggleReviewImport}>
                {t(excluded.has(pathKey(properties.path)) ? "Include again" : "Do not import")}
              </SetupAction>
            </div>
          </div>
          <div className="setup-emulation-property-art" role="group" aria-label={t("Artwork")}>
            {(Object.keys(artworkSlots) as ReviewArtworkKind[]).map((kind) => <ReviewArtwork key={kind} kind={kind}
              arcadeLabel={arcadeCoverLabel(properties)}
              sources={reviewSources[kind]} custom={reviewedArtwork(kind)} focus={focus("artwork:" + kind)}
              selected={active?.id === "artwork:" + kind} loading={loadingAssociation === pathKey(properties.path)} onOpen={() => { setPropertiesFocus("artwork:" + kind); setArtworkKind(kind); }} />)}
          </div>
        </div>
        </SetupScroll>
      </> : page === "enhancements" ? <>
        <div className="setup-emulation-intro setup-emulation-enhancements">
          <div className="setup-emulation-intro-copy">
            <header className="setup-head"><h1 className="setup-title">{t("Better than you remember them")}</h1></header>
            <div className="setup-emulation-intro-choices">
              <button type="button" {...focus("textures")} role="switch" aria-checked={downloadTextures}
                className={`aster-row setup-emulation-intro-choice setup-emulation-enhancement${active?.id === "textures" ? " is-focused" : ""}`}
                data-emulation-action="textures" onClick={enhancementsControls[0].run}>
                <AsterIcon name="photo" />
                <span><strong>{t("Download Texture Packs for my games")}</strong></span>
                <span aria-hidden="true" className={`switch${downloadTextures ? " on" : ""}`}><span /></span>
              </button>
            </div>
            <p className="setup-emulation-enhancement-note">{t("Texture Packs are reworkings of the game textures made by the community and by talented modders, bringing your games back to life like never before. Aster downloads them from archive.org or GameBanana after the import.")}</p>
            <div className="setup-emulation-intro-actions">
              <SetupAction data-emulation-action="continue" {...focus("continue")} focused={active?.id === "continue"}
                onClick={finishEnhancements}>{t("Continue")}</SetupAction>
            </div>
          </div>
          <EmulationMagicArt />
        </div>
      </> : <>
        {guideSlot}
        <header className="setup-head setup-emulation-heading">
          <h1 className="setup-title">{t("Picture and sound for your games")}</h1>
        </header>
        <div className="setup-picture-options" inert={saving}>
          <EmulationGraphicsControls preferences={preferences} focus={focus} viewport={graphicsViewport} select={setPreset} toggle={toggleGraphics}
            trailing={<EmulationAudio value={preferences.audioLayout ?? "native"} layouts={EMULATION_AUDIO_LAYOUTS}
              focus={focus("audio-layout")} open={audioOpen} onOpen={() => setAudioOpen(true)} onClose={() => setAudioOpen(false)}
              choose={choice => setPreferences(draft => ({ ...draft, audioLayout: choice === "native" || choice === "inherit" ? undefined : choice }))}
              priority={priority + 1} disabled={saving} />} />
        </div>
        <div className="setup-actions setup-emulation-actions">
          {saveError && <p className="setup-emulation-issue" role="alert">{saveError}</p>}
          <SetupAction data-emulation-action="continue" {...focus("continue")} focused={active?.id === "continue"} disabled={saving}
            aria-busy={saving} onClick={() => { void finishGraphics(); }}>
            {saving ? <AsterLoader micro={false} delay={0} /> : t("Continue")}
          </SetupAction>
        </div>
      </>}
      </motion.div>
    </AnimatePresence>
    </div>
    {associating && artworkGame?.emulationPlatform && properties && <GameAssociationPicker game={artworkGame}
      platformTitle={consoleTitle(artworkGame.emulationPlatform)}
      association={properties.metadata?.databaseId ? {
        source: "launchbox", id: 0, key: String(properties.metadata.databaseId), title: properties.metadata.title, year: properties.metadata.year,
      } : null}
      onClose={() => setAssociating(false)} onPick={pickAssociation} />}
    {properties && artworkKind && artworkGame && <ArtPicker game={artworkGame} onClose={() => setArtworkKind(undefined)}
      draft={{ kind: artworkSlots[artworkKind], picked: reviewArtwork ?? {}, pick: async (src, importLink, target) => {
        const key = pathKey(properties.path);
        // E56: the picker's tabs reach every slot, so save in the slot of the tab in use.
        const slot = Object.values(artworkSlots).find((value) => value === target);
        if (!slot) return null;
        const prepared = src === null ? null : await prepareReviewArtwork(properties.path, slot, src, importLink);
        setPreferences((draft) => {
          const reviewArtwork = { ...draft.reviewArtwork };
          const current = { ...reviewArtwork[key] };
          if (prepared) current[slot] = prepared;
          else delete current[slot];
          if (Object.keys(current).length) reviewArtwork[key] = current;
          else delete reviewArtwork[key];
          return { ...draft, reviewArtwork };
        });
        return prepared;
      }, force: async (slot, src) => {
        const key = pathKey(properties.path);
        const prepared = await prepareReviewArtwork(properties.path, slot, src, false, slot === "square_cover");
        setPreferences((draft) => ({ ...draft, reviewArtwork: { ...draft.reviewArtwork, [key]: { ...draft.reviewArtwork?.[key], [slot]: prepared } } }));
      } }} />}
    {renaming && properties && <TextPrompt presentation="onboarding" title={t("Rename")} hint={t("Name")}
      initial={gameName(properties)} maxLength={180} inputPriority={priority + 1}
      onDone={value => {
        if (value?.trim()) setPreferences(draft => ({
          ...draft, titles: { ...draft.titles, [pathKey(properties.path)]: value.trim() },
        }));
        setRenaming(false);
      }} />}
  </div>;
}
