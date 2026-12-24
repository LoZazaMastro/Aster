import { useControllerBatteries } from "../controllerBatteryState";
import { previewPadLight } from "../padLight";
import { AnimatePresence, motion, useIsPresent, useReducedMotion, type Variants } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { SetupGuide, type GuideSlot } from "../components/SetupGuide";
import { headphoneStep, preloadHeadphoneSong, startHeadphoneLeak, useHeadphoneSongSilent } from "../headphoneLeak";
import { SetupAccentCarousel } from "../components/SetupAccentCarousel";
import { SetupProgress } from "../components/SetupProgress";
import { ChatScene, CatalogScene, CoversScene, FarewellScene, FolderScene, GreetScene, MusicScene, NewsScene, ScreenScene, StartScene, ThemeScene, WeatherScene, AccentScene } from "../components/asterScenes";
import { api, toSrc } from "../api";
import { preloadImages } from "../artLoader";
import { useEaConnection } from "../useEaConnection";
import { externalStoreStatus, type ExternalStore, type ExternalStoreStatus } from "../asterApi";
import { DEFAULT_ACCENT, patchAster, saveSetupPad, saveStartupChoice, saveStartupMode } from "../aster";
import { useWindowsStartupMode } from "../runtimeMode";
import { useAutomaticAccent } from "../artworkAccent";
import { AccountFlow, steamCopy, xboxCopy } from "../components/AccountFlow";
import { AsterBackupPanel } from "../components/AsterBackupPanel";
import { appearanceAccents, appearanceThemes, themeChoice } from "../components/AppearanceChoices";
import { ModeIcon } from "../components/AsterIcon";
import { SettingsShortcutIcon } from "../components/SettingsShortcutIcon";
import { AmazonGamesIcon } from "../components/AmazonGamesIcon";
import { SetupDiscord } from "../components/DiscordAccount";
import { SetupControllerArt, SetupGameBar } from "../components/SetupGameBar";
import { SetupPadShortcuts } from "../components/PadShortcuts";
import { SetupEmulation } from "../components/SetupEmulation";
import { SetupRetroAchievements } from "../components/SetupRetroAchievements";
import { clearFolderDrafts, GameFolderImport, gameFolderGuideSlot } from "../components/GameFolderImport";
import { useEmbeddedFolderPickerOpen } from "../components/FolderPicker";
import { GamingStartupProcesses } from "../components/GamingStartupProcesses";
import { Glyph, SourceIcon } from "../components/Glyph";
import { EXTERNAL_STORES, ExternalStoreLink, usesInstalledStoreLibrary } from "../components/ExternalStoreLink";
import { useHints, type Hint } from "../components/Hints";
import { Img } from "../components/Img";
import { PreferenceDropdown } from "../components/PreferenceDropdown";
import { SetupAction } from "../components/SetupAction";
import { isSetupExtra, SetupExtras } from "../components/SetupExtras";
import { SetupNews } from "../components/SetupNews";
import { errorText, LANGUAGES, loadAllLanguages, resolveLanguageId, t, tIn } from "../i18n";
import { Layer, rumble, useInput } from "../input";
import { ease, screenEntryDuration, screenEntryScale } from "../motion";
import { updateRuntimeIcon } from "../runtimeIcon";
import { eyeSound, introSound, sound } from "../sound";
import { beginHomeIntro, introPupil } from "../homeIntro";
import { transitionTheme } from "../themeTransition";
import { closeSetup, setupDone, commitSettings, isGame, saveSettings, toast, useStore } from "../store";
import { guideLines, accentLines } from "../components/setupGuideLines";
import type { AsterSettings, Game } from "../types";
import "../components/setup-gaming-mode.css";
import { EmulationCoverStage, useLaunchBoxExamples } from "../components/SetupEmulationCovers";
import { SetupBoxExample, useBoxExample } from "../components/SetupBoxExample";
import "../components/startup-welcome.css";

const ALL_STEPS = ["language", "appearance", "artwork", "iidb", "games", "folders", "coverShape", "emulationCoverShape", "emulation", "retroAchievements", "music", "streaming", "discord", "weather", "news", "gameBar", "padShortcuts", "setupPad", "start", "done"] as const;
// Andrea (173): emulated games follow the games' cover shape, so their own step is no longer shown.
// Andrea, 21 Dec: the controller in game installers is part of accepting the setup's terms, so its step is gone too.
const STEPS: readonly (typeof ALL_STEPS)[number][] = ALL_STEPS.filter((step) => step !== "emulationCoverShape" && step !== "setupPad");
const STEP_LABEL: Record<(typeof STEPS)[number], string> = {
  language: "Language", appearance: "Appearance", games: "Libraries", folders: "Your games", emulation: "Emulation", retroAchievements: "RetroAchievements", music: "Music", streaming: "Stremio", discord: "Discord", weather: "Weather",
  coverShape: "Game cover shape", emulationCoverShape: "Emulated game cover shape", news: "News", artwork: "SteamGridDB", iidb: "iiDB", gameBar: "Xbox Game Bar", padShortcuts: "Controller shortcuts", setupPad: "Game installers", start: "Startup mode", done: "Let's start",
};

/** A language was confirmed in this setup. Module state: choosing one remounts the interface. */
let languagePicked = false;
// From A to Z by each language's own name (Andrea, 16 Dec), as in Settings.
const LANGUAGE_ORDER = LANGUAGES.map(({ id }) => id);
function LanguageRail({ index, active, reduced, onMove, variants, children }: {
  index: number; active: boolean; reduced: boolean; onMove: (direction: number) => void; variants: Variants; children: ReactNode;
}) {
  const rail = useRef<HTMLUListElement>(null);
  const align = useRef<(animate: boolean) => void>(() => {});
  const selected = useRef(index);
  selected.current = index;
  const move = useRef(onMove);
  move.current = onMove;
  useLayoutEffect(() => {
    const row = rail.current;
    if (!row) return;
    const update = () => {
      const remaining = row.scrollWidth - row.clientWidth - row.scrollLeft;
      row.toggleAttribute("data-more-left", row.scrollLeft > 1);
      row.toggleAttribute("data-more-right", remaining > 1);
    };
    align.current = (animate: boolean) => {
      const item = row.children[selected.current] as HTMLElement | undefined;
      if (!item) return;
      const left = item.offsetLeft + (item.offsetWidth - row.clientWidth) / 2;
      row.scrollTo({ left, behavior: animate ? "smooth" : "instant" });
      update();
    };
    align.current(false);
    row.addEventListener("scroll", update, { passive: true });
    const observer = new ResizeObserver(() => align.current(false));
    observer.observe(row);
    for (const item of Array.from(row.children)) observer.observe(item);
    return () => { observer.disconnect(); row.removeEventListener("scroll", update); };
  }, []);
  useLayoutEffect(() => { align.current(!reduced); }, [index, reduced]);
  useEffect(() => {
    const row = rail.current;
    if (!row || !active) return;
    let distance = 0, last = -Infinity;
    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey || event.metaKey || event.defaultPrevented) return;
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
      if (!delta) return;
      event.preventDefault();
      if (event.timeStamp - last > 160 || Math.sign(distance) !== Math.sign(delta)) distance = 0;
      last = event.timeStamp;
      distance += delta;
      if (!event.deltaMode && Math.abs(distance) < 38) return;
      move.current(Math.sign(distance));
      distance = 0;
    };
    row.addEventListener("wheel", wheel, { passive: false });
    return () => row.removeEventListener("wheel", wheel);
  }, [active]);
  return <motion.ul ref={rail} className="setup-langs" variants={variants}>{children}</motion.ul>;
}
const nativeName = (id: string) => LANGUAGES.find((l) => l.id === id)?.label ?? id;
const modeChoices = [
  ["desktop", "Desktop Mode", "Windows starts at the desktop and Aster opens by itself when Windows starts."],
  ["gaming", "Gaming Mode", "Windows loads the Aster shell instead of the desktop, without the other Windows processes."],
] as const;
const coverChoices = [["square", "Square format"], ["portrait", "Portrait"]] as const;
const emulationCoverChoices = [["original", "Original box"], ["square", "Square format"]] as const;
const pointerDelays = [250, 500, 1000, 2500, 5000] as const;
type GamingOptions = Pick<AsterSettings, "gamingStreamServices" | "xboxGameBar" | "gamingCursorAutoHide" | "gamingCursorDelay">;
type StartupStage = "modes" | "options";

function StartupCheck() {
  return <svg className="setup-startup-check" viewBox="0 0 20 20" fill="none" stroke="currentColor"
    strokeWidth="2.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="m4 10 4 4 8-8" />
  </svg>;
}

type SetupStore = "steam" | "xbox" | ExternalStore;
const STORES: { id: SetupStore; name: string; tag?: string }[] = [
  { id: "steam", name: "Steam" },
  { id: "xbox", name: "XBOX", tag: "Game Pass" },
  ...EXTERNAL_STORES,
];

interface Choice {
  id: string;
  run: () => void;
  /** Makes its own sound, so no click first. */
  quiet?: boolean;
}

/* The motion of Home's hero: the old step clears in a blink, the new one comes in piece by piece,
   so there's never an empty screen between steps. Steps share one layout and stay put. */
const LEAVE = 0.16;
const MotionSetupAction = motion.create(SetupAction);
const stepMotion = (reduced: boolean): Variants => ({
  enter: { opacity: reduced ? 1 : 0, scale: reduced ? 1 : screenEntryScale },
  show: { opacity: 1, scale: 1, transition: { duration: reduced ? 0 : screenEntryDuration, ease, staggerChildren: reduced ? 0 : .045, delayChildren: reduced ? 0 : .04 } },
  exit: { opacity: reduced ? 1 : 0, scale: reduced ? 1 : screenEntryScale, pointerEvents: "none", transition: { duration: reduced ? 0 : LEAVE } },
});
// Startup mode ↔ Gaming Mode swap in place with Aster's screen zoom. Scaling the whole tall stage about
// its centre moved the title at its top by about 10 px, so the stage (title) only fades and the zoom
// stays on the body under it.
const startupStageMotion = (reduced: boolean): Variants => ({
  enter: { opacity: reduced ? 1 : 0 },
  show: { opacity: 1, transition: { duration: reduced ? 0 : screenEntryDuration, ease } },
  exit: { opacity: reduced ? 1 : 0, transition: { duration: reduced ? 0 : .15, ease } },
});
const startupBodyMotion = (reduced: boolean): Variants => ({
  enter: { scale: reduced ? 1 : screenEntryScale },
  show: { scale: 1, transition: { duration: reduced ? 0 : screenEntryDuration, ease } },
  exit: { scale: reduced ? 1 : screenEntryScale, transition: { duration: reduced ? 0 : .15, ease } },
});
const pieceMotion = (back: boolean, reduced: boolean): Variants => ({
  enter: reduced ? { opacity: 1 } : { opacity: 0, x: back ? -28 : 28, filter: "blur(6px)" },
  show: { opacity: 1, x: 0, filter: "blur(0px)", transition: { duration: reduced ? 0 : .55, ease } },
  exit: { opacity: reduced ? 1 : 0, transition: { duration: reduced ? 0 : .2 } },
});
const groupMotion: Variants = {
  enter: {},
  show: { transition: { staggerChildren: 0.04, delayChildren: 0.1 } },
};

/** A new language remounts the interface; setup then shouldn't fade in a second time. */
let shown = false;
/** The step to come in after that remount, as it would have without one. */
let enterAfterRemount = false;

export function Setup({ paused = false }: { paused?: boolean }) {
  const step = useStore((s) => s.setupStep);
  // The song Aster listens to on the Music step: fetched as soon as setup starts (or reused from an earlier
  // run), so it's ready by the time the Music step is reached.
  useEffect(() => { if (step !== null) preloadHeadphoneSong(); }, [step]);
  useEffect(() => {
    if (step === null) { shown = false; clearFolderDrafts(); }
  }, [step]);
  return <AnimatePresence>{step !== null && <SetupScreen key="setup" step={step} paused={paused} />}</AnimatePresence>;
}

const go = (step: number) => useStore.setState({ setupStep: step });

const libraryCovers = (game: Game) => game.art.cover.length ? game.art.cover : game.art.squareCover ?? [];
const byRecent = (a: Game, b: Game) => (b.lastPlayed ?? 0) - (a.lastPlayed ?? 0);

type Focus = { className: string; onClick: () => void };
/** While it searches, Aster is drawn by the step itself, among the discs: the guide only brings the bubble. */
const EMULATION_SEARCH_SLOT: GuideSlot = { selector: ".setup-emulation-content:last-child .setup-guide-slot.is-scan", bubble: "above", ghost: true };

/** Where Aster stands on each screen of setup: the slot the step keeps for it, and its bubble's side. */
type GuideKey = (typeof STEPS)[number] | "appearance-theme" | "appearance-accent";
const SLOT = ".setup-guide-slot";
/** How long the focus rests on a language or a colour before Aster's bubble says it (Andrea, 17 Dec). */
const BUBBLE_REST_MS = 500;
const GUIDE_SLOTS: Partial<Record<GuideKey, GuideSlot>> = {
  language: { selector: SLOT, bubble: "above" },
  "appearance-theme": { selector: SLOT, bubble: "say" },
  "appearance-accent": { selector: SLOT, bubble: "say" },
  folders: gameFolderGuideSlot,
  emulation: { selector: ".setup-emulation-content:last-child .setup-emulation-guide .setup-guide-slot", bubble: "right" },
  music: { selector: SLOT, bubble: "say" },
  weather: { selector: SLOT, bubble: "say" },
  news: { selector: SLOT, bubble: "say" },
  start: { selector: SLOT, bubble: "say" },
  done: { selector: SLOT, bubble: "above" },
};

function SetupScreen({ step, paused }: { step: number; paused: boolean }) {
  const id = STEPS[step];
  const interactive = useIsPresent() && !paused;
  const previousFocus = useRef<HTMLElement | null>(null);
  const setupRoot = useRef<HTMLDivElement>(null);
  const wasPaused = useRef(paused);
  useLayoutEffect(() => {
    if (wasPaused.current && interactive && previousFocus.current?.isConnected) {
      previousFocus.current.focus({ preventScroll: true });
    }
    wasPaused.current = paused;
  }, [paused, interactive]);
  const settings = useStore((s) => s.settings);
  const games = useStore((s) => s.games);
  const scanning = useStore((s) => s.scanning);
  const accounts = useStore((s) => s.accounts);
  const startupMode = useWindowsStartupMode(id === "start" && interactive, !!settings?.aster?.gamingModeDefault);
  const [startupModeDraft, setStartupModeDraft] = useState<boolean>();
  const startupGaming = startupModeDraft ?? (startupMode.failed ? undefined : startupMode.enabled);
  const desktopMode = startupGaming !== true;
  // Whether Aster opens when the PC starts at all: the two modes are a choice only then.
  const [startupEntry, setStartupEntry] = useState(false);
  const [startupOpenDraft, setStartupOpenDraft] = useState<boolean>();
  useEffect(() => {
    if (id === "start" && interactive) void api.getAutostart().then(setStartupEntry, () => {});
  }, [id, interactive]);
  const startupOpen = startupOpenDraft ?? (startupGaming === true || startupEntry);
  const [startupStage, setStartupStage] = useState<StartupStage>("modes");
  const [startupReady, setStartupReady] = useState<StartupStage>("modes");
  // The stage on screen: the guide's line (and the room the heading keeps for it) changes only once the
  // previous stage has faded out. Changing it with the press grew the heading while the old title was
  // still visible and moved it by up to 32 px (WebView2, R120).
  const [startupShown, setStartupShown] = useState<StartupStage>("modes");
  const [startupProcesses, setStartupProcesses] = useState(false);
  const [pointerDelayOpen, setPointerDelayOpen] = useState(false);
  const [pointerDelayFocus, setPointerDelayFocus] = useState("250");
  const [gamingOptions, setGamingOptions] = useState<GamingOptions>({});
  const [startupBusy, setStartupBusy] = useState(false);
  const [flow, setFlow] = useState<SetupStore | null>(null);
  const [restoreBackup, setRestoreBackup] = useState(false);
  const reducedMotion = useReducedMotion();
  const [externalStores, setExternalStores] = useState<Partial<Record<ExternalStore, ExternalStoreStatus>>>({});
  const [appearanceTheme, setAppearanceTheme] = useState(settings?.aster?.theme ?? "dark");
  const [appearanceAccent, setAppearanceAccent] = useState(settings?.aster?.accent ?? DEFAULT_ACCENT);
  const visibleAccent = useAutomaticAccent();
  const [appearanceBusy, setAppearanceBusy] = useState(false);
  const [coverShape, setCoverShape] = useState(settings?.aster?.gameCoverShape ?? "portrait");
  const [coverSaving, setCoverSaving] = useState(false);
  const [padSaving, setPadSaving] = useState(false);
  const [emulationCover, setEmulationCover] = useState(settings?.aster?.emulationCoverShape ?? "original");
  const boxIndex = useBoxExample(id === "coverShape");
  const beforeLibraries = step <= STEPS.indexOf("games");
  // Use the same merged library as the main UI. It already resolves ownership
  // against installed copies. Only named stores contribute to this step.
  const libraries = useMemo(() => {
    const rows = new Map<string, Map<string, Game>>(STORES.map(store => [store.id, new Map()]));
    for (const game of games) {
      const row = rows.get(game.source);
      if (!row || game.hidden || !isGame(game)) continue;
      const previous = row.get(game.id);
      if (!previous || (!libraryCovers(previous).length && libraryCovers(game).length)) row.set(game.id, game);
    }
    return STORES.map(store => {
      const own = rows.get(store.id)!;
      const covers = Array.from(own.values()).filter(game => libraryCovers(game).length).sort(byRecent).slice(0, 3);
      return { store, count: own.size, covers };
    });
  }, [games]);
  // A folder browser fills the stage: Aster steps aside until it closes.
  const folderPicking = useEmbeddedFolderPickerOpen();
  const [emulationGuide, setEmulationGuide] = useState<string | null>(null);
  /** The step is clearing before a new language remounts everything. */
  const [leaving, setLeaving] = useState(false);
  // The folder picker unmounts the mascot. The music belongs to the whole step.
  const beat = useRef<((strength: number) => void) | null>(null);
  const songSilent = useHeadphoneSongSilent();
  useEffect(() => {
    if (id !== "music" || leaving) return;
    headphoneStep(true);
    return () => headphoneStep(false);
  }, [id, leaving]);
  useEffect(() => {
    if (id !== "music" || leaving || reducedMotion || songSilent) return;
    return startHeadphoneLeak(strength => beat.current?.(strength));
  }, [id, leaving, reducedMotion, songSilent]);
  /** A was pressed on the last step: the launch plays, then Home. */
  const [launching, setLaunching] = useState(false);
  const welcomeTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(welcomeTimer.current), []);
  const extra = id === "folders" || id === "emulation" || id === "retroAchievements" || isSetupExtra(id) || id === "news" || id === "discord" || id === "gameBar" || id === "padShortcuts";
  const canSkip = id !== "language" && id !== "appearance" && id !== "done";
  const current = resolveLanguageId(settings?.language);
  const [index, setIndex] = useState(0);
  // The first setup opens the language choice on English (Andrea, 16 Dec); coming back to it, or a
  // later setup, keeps the language chosen.
  const [languageIndex, setLanguageIndex] = useState(() => Math.max(0, LANGUAGE_ORDER.indexOf(languagePicked || setupDone() ? current : "en")));
  // The language choice greets in the language in focus: every listed language is ready before it shows.
  const [, setLanguagesArrived] = useState(false);
  useEffect(() => {
    if (id !== "language") return;
    let live = true;
    void loadAllLanguages().then(() => { if (live) setLanguagesArrived(true); });
    return () => { live = false; };
  }, [id]);
  const [backupFocused, setBackupFocused] = useState(false);
  /** Appearance comes in two moments: the theme, then the accent colour. */
  const [appearanceStage, setAppearanceStage] = useState<"theme" | "accent">("theme");
  // Once the row starts moving the selected swatch itself remains the pupil.
  const [carouselPupil, setCarouselPupil] = useState(false);
  const hasDualSense = useControllerBatteries().some(pad => pad.profile.model === "dualsense");
  const [languageChosen, setLanguageChosen] = useState(false);
  const languageStep = useRef<HTMLElement>(null);
  const scrollStep = useRef<HTMLElement>(null);
  const [firstShow] = useState(!shown);
  // Read during render, reset after: StrictMode renders twice and both must see it.
  const enterNow = useRef(firstShow || enterAfterRemount).current;
  // Which way the steps slide, settled once per step: later renders must not flip it mid-slide.
  const dir = useRef({ step, from: step, back: false });
  if (dir.current.step !== step) dir.current = { step, from: dir.current.step, back: step < dir.current.step };
  const piece = pieceMotion(dir.current.back, !!reducedMotion);
  const crossedWelcome = id === "done" || STEPS[dir.current.from] === "done";

  useEffect(() => {
    shown = true;
    enterAfterRemount = false;
    api.accountsStatus().then((accounts) => useStore.setState({ accounts }), () => {});
  }, []);
  useEffect(() => {
    if (id === "appearance") {
      const theme = settings?.aster?.theme ?? "dark";
      setAppearanceTheme(theme);
      setAppearanceAccent(settings?.aster?.accent ?? DEFAULT_ACCENT);
      const back = dir.current.back;
      setAppearanceStage(back ? "accent" : "theme");
      setCarouselPupil(false);
      setIndex(back ? 0 : theme === "light" ? 1 : 0);
    } else if (id === "coverShape") {
      const saved = settings?.aster?.gameCoverShape ?? "portrait";
      setCoverShape(saved);
      setIndex(saved === "square" ? 0 : 1);
    } else if (id === "emulationCoverShape") {
      const saved = settings?.aster?.emulationCoverShape ?? "original";
      setEmulationCover(saved);
      setIndex(saved === "square" ? 1 : 0);
    } else if (id === "setupPad") {
      setIndex(settings?.aster?.setupPad === false ? 1 : 0);
    } else if (id === "start") {
      const prefs = settings?.aster;
      const suggested = !setupDone() && prefs?.gamingModeDefault === true ? true : undefined;
      setStartupModeDraft(suggested);
      setStartupOpenDraft(undefined);
      setStartupStage("modes");
      setStartupReady("modes");
      setStartupShown("modes");
      setStartupProcesses(false);
      setPointerDelayOpen(false);
      setGamingOptions({
        gamingStreamServices: prefs?.gamingStreamServices !== false,
        xboxGameBar: !!prefs?.xboxGameBar,
        gamingCursorAutoHide: prefs?.gamingCursorAutoHide !== false,
        gamingCursorDelay: prefs?.gamingCursorDelay ?? 250,
      });
      setIndex(0);
    } else {
      setIndex(0);
      if (id === "language") {
        setLanguageIndex(Math.max(0, LANGUAGE_ORDER.indexOf(languagePicked || setupDone() ? current : "en")));
        setBackupFocused(false);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [step]);

  useEffect(() => {
    if (id !== "appearance") return;
    return () => {
      const { settings, accent } = useStore.getState();
      updateRuntimeIcon((settings?.aster?.accent ?? DEFAULT_ACCENT) || accent);
    };
  }, [id]);
  useEffect(() => {
    if (id === "appearance") updateRuntimeIcon(appearanceAccent || visibleAccent);
  }, [id, appearanceAccent, visibleAccent]);
  // Andrea, 14 Dec: the DualSense light follows the colour turning through Aster's eye, before it is confirmed.
  useEffect(() => {
    if (id !== "appearance") return;
    // The automatic choice has no colour of its own: the pad then follows the colour turning on screen.
    previewPadLight(appearanceAccent || null);
    return () => previewPadLight(null);
  }, [id, appearanceAccent, visibleAccent]);

  useEffect(() => {
    if (!beforeLibraries) return;
    preloadImages(libraries.flatMap(({ covers }) => covers.map(game => toSrc(libraryCovers(game)[0]))));
  }, [libraries, beforeLibraries]);

  useEaConnection(id === "games" && flow !== "ea", status => setExternalStores(previous => ({ ...previous, ea: status })));
  useEffect(() => {
    if (id !== "games" || flow) return;
    let active = true;
    for (const { id: provider } of EXTERNAL_STORES) {
      if (provider === "ea") continue;
      void externalStoreStatus(provider).then((status) => {
        if (active) setExternalStores((previous) => ({ ...previous, [provider]: status }));
      }, () => {});
    }
    return () => { active = false; };
  }, [id, flow]);

  const next = () => go(step + 1);
  const confirmSetupPad = (setupPad: boolean) => {
    setPadSaving(true);
    void saveSetupPad(setupPad)
      .then(next, (reason) => toast(errorText(reason), "warn"))
      .finally(() => setPadSaving(false));
  };
  const confirmCoverShape = () => {
    setCoverSaving(true);
    void commitSettings((current) => ({ ...current, aster: { ...current.aster, gameCoverShape: coverShape } }))
      .then(next, (reason) => toast(errorText(reason), "warn"))
      .finally(() => setCoverSaving(false));
  };
  const confirmEmulationCover = () => {
    setCoverSaving(true);
    void commitSettings((current) => ({ ...current, aster: { ...current.aster, emulationCoverShape: emulationCover } }))
      .then(next, (reason) => toast(errorText(reason), "warn"))
      .finally(() => setCoverSaving(false));
  };
  const launchBoxExamples = useLaunchBoxExamples(id === "emulationCoverShape");
  const confirmAppearance = () => {
    setAppearanceBusy(true);
    const previous = useStore.getState().settings;
    const pending = patchAster({ theme: appearanceTheme, accent: appearanceAccent });
    const attempted = useStore.getState().settings;
    void pending.then(next, (reason) => {
      if (useStore.getState().settings === attempted) useStore.setState({ settings: previous });
      toast(errorText(reason), "warn");
    }).finally(() => setAppearanceBusy(false));
  };
  const steam = accounts?.steam;
  const xboxTag = accounts?.xboxGamertag?.trim() || null;
  const completeStartup = async () => {
    setStartupBusy(true);
    try {
      if (!startupOpen) await saveStartupChoice("off");
      else if (desktopMode) await saveStartupChoice("desktop");
      else await saveStartupMode(true, gamingOptions);
      next();
    } catch (reason) {
      toast(errorText(reason), "warn");
    } finally {
      setStartupBusy(false);
    }
  };
  const startupNext = () => {
    if (startupOpen && startupGaming === undefined) return;
    if (!startupOpen || desktopMode || startupStage === "options") { void completeStartup(); return; }
    setStartupStage("options");
    setIndex(0);
  };
  const pointerDimming = gamingOptions.gamingCursorAutoHide !== false;
  const pointerDelayMs = gamingOptions.gamingCursorDelay ?? 250;
  const selectPointerDelay = (value: string) => {
    setPointerDelayOpen(false);
    setGamingOptions((previous) => ({ ...previous, gamingCursorDelay: Number(value) }));
  };
  const runtimeChoices: Choice[] = [
    { id: "stream", quiet: true, run: () => setGamingOptions((previous) => ({ ...previous, gamingStreamServices: previous.gamingStreamServices === false })) },
    { id: "game-bar", quiet: true, run: () => setGamingOptions((previous) => ({ ...previous, xboxGameBar: !previous.xboxGameBar })) },
    { id: "pointer", quiet: true, run: () => setGamingOptions((previous) => ({ ...previous, gamingCursorAutoHide: previous.gamingCursorAutoHide === false })) },
    ...(pointerDimming ? [{ id: "pointer-delay", quiet: true, run: () => {
      setPointerDelayFocus(String(pointerDelayMs));
      setPointerDelayOpen(!pointerDelayOpen);
    } }] : []),
    { id: "processes", run: () => setStartupProcesses(true) },
    { id: "next", run: startupNext },
  ];

  // ---- What can be chosen on this step, in reading order.
  let choices: Choice[] = [];
  if (id === "language") {
    choices = LANGUAGE_ORDER.map((lang) => ({
      id: lang,
      run: () => {
        // Aster smiles at the choice, then the step moves on.
        setLanguageChosen(true);
        languagePicked = true;
        const smile = reducedMotion ? 0 : 420;
        const move = () => { setLanguageChosen(false); next(); };
        const saveLanguage = () => saveSettings({ language: lang }).catch((reason) => toast(errorText(reason), "warn"));
        if (!settings || settings.language === lang) { window.setTimeout(move, smile); return; }
        if (current === lang) {
          void saveLanguage();
          window.setTimeout(move, smile);
          return;
        }
        // A new language remounts the whole interface: clear this step first, then the next one
        // comes in, already in that language.
        window.setTimeout(() => {
          setLeaving(true);
          setTimeout(() => {
            enterAfterRemount = true;
            go(step + 1);
            void saveLanguage();
          }, reducedMotion ? 0 : LEAVE * 1000);
        }, smile);
      },
    }));
  } else if (id === "appearance" && appearanceStage === "theme") {
    choices = [
      ...appearanceThemes.map(([theme]) => ({ id: themeChoice(theme), run: () => { if (theme !== appearanceTheme) void transitionTheme(() => setAppearanceTheme(theme), "fade"); } })),
      { id: "next", run: () => { setAppearanceStage("accent"); setIndex(0); } },
    ];
  } else if (id === "appearance") {
    choices = [
      { id: "accent-carousel", run: confirmAppearance },
    ];
  } else if (id === "games") {
    choices = [
      ...STORES.map(({ id: store }) => ({ id: store, run: () => setFlow(store) })),
      { id: "next", run: next },
    ];
  } else if (id === "coverShape") {
    choices = [
      ...coverChoices.map(([format]) => ({ id: format, run: () => setCoverShape(format) })),
      { id: "next", run: confirmCoverShape },
    ];
  } else if (id === "emulationCoverShape") {
    choices = [
      ...emulationCoverChoices.map(([format]) => ({ id: format, run: () => setEmulationCover(format) })),
      { id: "next", run: confirmEmulationCover },
    ];
  } else if (id === "setupPad") {
    choices = [
      { id: "offer", run: () => confirmSetupPad(true) },
      { id: "decline", run: () => confirmSetupPad(false) },
    ];
  } else if (id === "start") {
    choices = startupStage === "options" ? runtimeChoices
      : [
          { id: "open", run: () => setStartupOpenDraft(!startupOpen) },
          ...(startupOpen ? [
            { id: "desktop", run: () => setStartupModeDraft(false) },
            { id: "gaming", run: () => setStartupModeDraft(true) },
          ] : []),
          { id: "next", run: startupNext },
        ];
  } else if (id === "done") {
    choices = [
      {
        id: "play",
        quiet: true,
        run: () => {
          if (welcomeTimer.current !== undefined) return;
          // The Home takes it from here (HomeIntro): the camera dives into the pupil, then the Home composes itself.
          welcomeTimer.current = 0;
          setLaunching(true);
          beginHomeIntro(introPupil(document.querySelector(".setup-guide-eye .aster-eye-pupil")));
          if (!reducedMotion) introSound.zoom();
          rumble(0.3, 0.6, 220);
        },
      },
    ];
  }

  const i = id === "language" ? backupFocused ? LANGUAGE_ORDER.length : languageIndex
    : Math.min(index, Math.max(0, choices.length - 1));
  const selectFocus = (selection: number) => {
    if (id !== "language") return setIndex(selection);
    setBackupFocused(selection === LANGUAGE_ORDER.length);
    if (selection < LANGUAGE_ORDER.length) setLanguageIndex(selection);
  };
  useLayoutEffect(() => {
    if (!interactive || id !== "language" || restoreBackup) return;
    const choice = languageStep.current?.querySelectorAll<HTMLButtonElement>(".setup-langs button, .setup-backup-entry button")[i];
    if (!choice) return;
    const welcome = choice.closest(".app[inert]");
    if (!welcome) return choice.focus({ preventScroll: true });
    // At first launch the welcome animation keeps the shell inert until it exits.
    const observer = new MutationObserver(() => {
      if (welcome.hasAttribute("inert")) return;
      observer.disconnect();
      choice.focus({ preventScroll: true });
    });
    observer.observe(welcome, { attributes: true, attributeFilter: ["inert"] });
    return () => observer.disconnect();
  }, [id, i, restoreBackup, interactive]);
  const previewLanguage = id === "language" ? LANGUAGE_ORDER[languageIndex] ?? current : undefined;
  // The new step is not on screen until the old one has faded out: a second press in that moment acted on a
  // step nobody could see yet (Steam's sign-in opened behind the fade, Startup mode was skipped). If the end
  // of the fade is never reported, the step counts as shown after 1.5 s anyway.
  const settledStep = useRef(id);
  const [, settleStep] = useState(0);
  useEffect(() => {
    if (settledStep.current === id) return;
    const timer = setTimeout(() => { settledStep.current = id; settleStep((n) => n + 1); }, 1500);
    return () => clearTimeout(timer);
  }, [id]);
  const busy = settledStep.current !== id || leaving || launching || appearanceBusy || coverSaving || padSaving || startupBusy || startupProcesses
    || id === "language" && languageChosen || id === "start" && startupReady !== startupStage;
  useLayoutEffect(() => {
    if ((id !== "start" && id !== "setupPad" && id !== "coverShape" && id !== "emulationCoverShape") || paused || busy || pointerDelayOpen) return;
    const target = scrollStep.current?.querySelector<HTMLButtonElement>("button.is-focused");
    target?.focus({ preventScroll: true });
    target?.scrollIntoView({ block: "nearest" });
  }, [i, id, startupStage, paused, busy, pointerDelayOpen]);
  const activate = (c: Choice | undefined) => {
    if (busy || !c) return;
    if (!c.quiet) sound.select();
    c.run();
  };
  /** What makes an element the choice with this id, for pad, keys, mouse and touch alike. */
  const focus = (choiceId: string): Focus => {
    const n = choices.findIndex((c) => c.id === choiceId);
    return {
      className: n === i ? "is-focused" : "",
      onClick: () => {
        // A click on a choice still fading out belongs to no choice on the screen now.
        if (n < 0) return;
        selectFocus(n);
        activate(choices[n]);
      },
    };
  };
  /** A text action with a line under it, like Aster's tabs. The hint bar names the button once;
   *  an A here too would sit right above it. */
  const pointAtCover = (position: number) => {
    if (!busy && index !== position && document.documentElement.hasAttribute("data-pointer-navigation")) setIndex(position);
  };
  const action = (choiceId: string, label: string, working = false) => {
    const f = focus(choiceId);
    return (
      <MotionSetupAction key={choiceId} variants={piece} focused={!!f.className}
        compact={choiceId !== "next" && choiceId !== "play" && id !== "setupPad" && !(id === "start" && startupStage === "options")}
        data-startup-choice={id === "start" ? choiceId : undefined}
        aria-busy={working || undefined} onClick={f.onClick}
        onPointerMove={id === "coverShape" || id === "emulationCoverShape"
          ? () => pointAtCover(choices.findIndex((choice) => choice.id === choiceId)) : undefined}
        onFocus={choiceId === "restore-backup" ? () => setBackupFocused(true) : id === "start" || id === "setupPad" || id === "coverShape" || id === "emulationCoverShape"
          ? () => setIndex(choices.findIndex((choice) => choice.id === choiceId)) : undefined}>
        {label}
        {working && <span className="spinner" />}
      </MotionSetupAction>
    );
  };

  // ---- Accent: a carousel through Aster's eye.
  const carouselColors = appearanceAccents.map(([label, color]) => ({ id: label, label, color: color || visibleAccent, automatic: color === "" }));
  const accentIndex = Math.max(0, appearanceAccents.findIndex(([, color]) => color === appearanceAccent));
  const pickAccent = (n: number) => {
    const count = appearanceAccents.length;
    const target = appearanceAccents[((n % count) + count) % count][1];
    if (target === appearanceAccent) return;
    setAppearanceAccent(target);
    setCarouselPupil(true);
  };
  const landAccent = useCallback(() => {
    eyeSound.lock();
  }, []);

  // ---- The step itself.
  let content: ReactNode;
  if (id === "language") {
    const looking = previewLanguage ?? current;
    content = (
      <>
        {/* Aster says hello from the slot: its eye is the «a» of the name; the heading is for screen readers. */}
        <h1 className="setup-sr-only" lang={looking}>{tIn(looking, "Welcome to")} Aster</h1>
        <div className="setup-guide-slot is-wordmark" aria-hidden="true" />
        <LanguageRail index={languageIndex} active={interactive && !restoreBackup && !busy} reduced={!!reducedMotion}
          variants={piece} onMove={direction => setLanguageIndex(value => Math.max(0, Math.min(LANGUAGE_ORDER.length - 1, value + direction)))}>
          {LANGUAGE_ORDER.map((lang, selection) => {
            const f = focus(lang);
            return (
              <li key={lang}>
                <button type="button" lang={lang} className={`setup-lang ${f.className} ${lang === current ? "is-chosen" : ""}`}
                  onFocus={() => selectFocus(selection)} onClick={f.onClick}>
                  {nativeName(lang)}
                </button>
              </li>
            );
          })}
        </LanguageRail>
      </>
    );
  } else if (id === "appearance") {
    const fade = { duration: reducedMotion ? 0 : .24, ease };
    // Named states, so the pieces inside (Continue) get their "show" too when a stage mounts.
    const stageMotion: Variants = { enter: { opacity: 0 }, show: { opacity: 1, transition: fade }, exit: { opacity: 0, transition: fade } };
    // Two moments on one stage: title, Aster in the middle with the choices on either side, its
    // line below, Continue last. The theme words flank the eye; the colours turn through it.
    content = <AnimatePresence mode="wait" initial={false}>
      {appearanceStage === "theme" ? <motion.section key="theme" className="setup-stage is-theme"
        variants={stageMotion} initial="enter" animate="show" exit="exit">
        <h1 className="setup-stage-title">{t("Theme")}</h1>
        <div className="setup-stage-center setup-theme-choices" role="group" aria-label={t("Theme")}>
          {appearanceThemes.map(([theme, label], n) => {
            const f = focus(themeChoice(theme));
            return <button key={theme} type="button" className={`setup-theme-word is-${n ? "end" : "start"} ${f.className}`}
              aria-pressed={theme === appearanceTheme} data-appearance-choice={themeChoice(theme)} onClick={f.onClick}>
              <span>{t(label)}</span>
            </button>;
          }).flatMap((button, n) => n === 0 ? [button, <div key="slot" className="setup-guide-slot is-stage" aria-hidden="true" />] : [button])}
        </div>
        <div className="setup-guide-say" aria-hidden="true" />
        <div className="setup-stage-actions">{action("next", t("Continue"))}</div>
      </motion.section> : <motion.section key="accent" className="setup-stage is-accent"
        variants={stageMotion} initial="enter" animate="show" exit="exit">
        <h1 className="setup-stage-title">{t("Accent color")}</h1>
        <div className="setup-stage-center">
          <div className="setup-guide-slot is-stage" aria-hidden="true" />
        </div>
        <div className="setup-guide-say">
          {hasDualSense && <motion.p className="setup-accent-light"
          initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: reducedMotion ? 0 : .18, delay: reducedMotion ? 0 : .65 }}>
            {t("Watch the light on your DualSense")}
          </motion.p>}
        </div>
      </motion.section>}
    </AnimatePresence>;
  } else if (id === "games") {

    const n = libraries.reduce((sum, row) => sum + row.count, 0);
    content = (
      <>
        <motion.div className="setup-head" variants={piece}>
          {n > 0 ? (
            <div className="setup-count">
              <span className="setup-num">{n}</span>
              <span className="setup-what">{n === 1 ? t("game found in your stores") : t("games found in your stores", { n })}</span>
            </div>
          ) : (
            <h1 className="setup-title">{scanning ? t("Looking for your games…") : t("No games yet")}</h1>
          )}
        </motion.div>
        <motion.ul className="setup-stores" variants={groupMotion}>
          {libraries.map(({ store, count, covers }) => {
            const storeId = store.id;
            const external = storeId !== "steam" && storeId !== "xbox";
            const status = external ? externalStores[storeId] : undefined;
            const signedIn = storeId === "steam" ? !!steam?.connected : storeId === "xbox" ? !!xboxTag : !!status?.connected;
            const f = focus(storeId);
            const installedLibrary = usesInstalledStoreLibrary(storeId, status);
            const actionLabel = signedIn ? t("Connected") : installedLibrary ? t("Installed games") : t("Connect");
            // Andrea, 14 Dec: «Collega» is an action, shown with its button in front and only on the tile in focus.
            const connects = !signedIn && !installedLibrary;
            return <motion.li key={storeId} variants={piece}>
              <button type="button" className={`setup-store is-account ${f.className}`}
                data-setup-store={storeId} onClick={f.onClick}>
                {storeId === "amazon"
                  ? <AmazonGamesIcon />
                  : <SourceIcon source={storeId} />}
                <b>{store.name}{store.tag && <span className="setup-tag">{store.tag}</span>}</b>
                <span className="setup-store-count">{count ? (count === 1 ? t("1 game") : t("{n} games", { n: count })) : external && !signedIn ? "" : t("No games")}</span>
                <span className="setup-minis" aria-hidden="true">
                  {covers.map((g) => <span key={g.id} className="setup-mini"><Img srcs={libraryCovers(g)} /></span>)}
                </span>
                <span className={`setup-state ${signedIn ? "is-good" : "is-do"}${connects ? " is-action" : ""}`}>{connects && <Glyph b="a" size={.8} />}{actionLabel}</span>
              </button>
            </motion.li>;
          })}
        </motion.ul>
        <motion.div className="setup-actions" variants={groupMotion}>
          {action("next", t("Continue"))}
        </motion.div>
      </>
    );

  } else if (id === "folders") {
    content = <GameFolderImport onClose={() => go(step - 1)} onContinue={next} />;
  } else if (id === "emulation") {
    content = <SetupEmulation onBack={() => go(step - 1)} onNext={next} onGuideChange={setEmulationGuide} />;
  } else if (id === "coverShape") {
    content = <section className="setup-extra setup-gaming-mode setup-two-choice setup-cover-format">
      <motion.div className="setup-extra-heading" variants={piece}>
        <h1>{t("Choose your game cover shape")}</h1>
        <p>{t("Square lines up all covers. Vertical / Original keeps PC covers tall and preserves the original box shape of each console.")}</p>
      </motion.div>
      <motion.div className="setup-startup-body" variants={groupMotion}>
        <motion.div className="setup-startup-cards" role="group" aria-label={t("Game cover shape")} variants={groupMotion}>
          {coverChoices.map(([format, label], position) => {
            const option = focus(format);
            return <motion.div key={format} className="setup-startup-choice" variants={piece}>
              <SetupAction className="setup-cover-choice" aria-pressed={coverShape === format} focused={!!option.className}
                onFocus={() => setIndex(position)} onPointerMove={() => pointAtCover(position)} onClick={option.onClick}>
                <SetupBoxExample index={boxIndex} square={format === "square"} />
                <span className="setup-cover-choice-label"><span className="setup-cover-check"><StartupCheck /></span>{t(format === "portrait" ? "Vertical / Original" : label)}</span>
              </SetupAction>
            </motion.div>;
          })}
        </motion.div>
        <motion.small className="setup-cover-note" variants={piece}>
          {t("Aster downloads both cover formats where available, so you can switch anytime without downloading the whole set again.")}
        </motion.small>
        <motion.div className="setup-gaming-actions" variants={groupMotion}>
          {action("next", t("Continue"), coverSaving)}
        </motion.div>
      </motion.div>
    </section>;
  } else if (id === "emulationCoverShape") {
    // Andrea, 9 Dec: the emulation library chooses apart from the PC games, between each console's own box
    // and a square; real boxes of different consoles take turns so the difference shows at a glance.
    content = <section className="setup-extra setup-gaming-mode setup-two-choice setup-cover-format">
      <motion.div className="setup-extra-heading" variants={piece}>
        <h1>{t("Choose the cover shape for emulated games")}</h1>
      </motion.div>
      <motion.div className="setup-startup-body" variants={groupMotion}>
        <motion.div className="setup-startup-cards" role="group" aria-label={t("Emulated game cover shape")} variants={groupMotion}>
          {emulationCoverChoices.map(([format, label], position) => {
            const option = focus(format);
            return <motion.div key={format} className="setup-startup-choice" variants={piece}>
              <SetupAction className="setup-cover-choice" aria-pressed={emulationCover === format} focused={!!option.className}
                onFocus={() => setIndex(position)} onPointerMove={() => pointAtCover(position)} onClick={option.onClick}>
                <EmulationCoverStage shape={format} examples={launchBoxExamples.examples} shown={launchBoxExamples.shown} />
                <span className="setup-cover-choice-label"><span className="setup-cover-check"><StartupCheck /></span>{t(label)}</span>
              </SetupAction>
            </motion.div>;
          })}
        </motion.div>
        <motion.small className="setup-cover-note" variants={piece}>
          {t("Original box keeps each console's own box shape, as LaunchBox has it: shorter for PS3, wider for Nintendo 64. Your PC games keep the shape you just chose.")}
        </motion.small>
        <motion.div className="setup-gaming-actions" variants={groupMotion}>
          {action("next", t("Continue"), coverSaving)}
        </motion.div>
      </motion.div>
    </section>;
  } else if (id === "retroAchievements") {
    content = <SetupRetroAchievements onBack={() => go(step - 1)} onNext={next} />;
  } else if (id === "discord") {
    content = <SetupDiscord onBack={() => go(step - 1)} onNext={next} />;
  } else if (isSetupExtra(id)) {
    content = <SetupExtras step={id} onBack={() => go(step - 1)} onNext={next} />;
  } else if (id === "news") {
    content = <SetupNews onBack={() => go(step - 1)} onNext={next} />;
  } else if (id === "gameBar") {
    content = <SetupGameBar onBack={() => go(step - 1)} onNext={next} back={dir.current.back} />;
  } else if (id === "padShortcuts") {
    content = <SetupPadShortcuts onBack={() => go(step - 1)} onNext={next} back={dir.current.back} />;
  } else if (id === "setupPad") {
    content = <section className="setup-extra setup-game-bar" aria-labelledby="setup-pad-title">
      <div className="setup-extra-heading">
        <SetupControllerArt installer back={dir.current.back} />
        <h1 id="setup-pad-title">{t("Game installers")}</h1>
        <div className="setup-game-bar-copy">
          <p>{t("Some game installers need administrator access. Should Aster offer you the option to use your controller as a mouse in those windows?")}</p>
          <p>{t("You can change your choice in Settings › System. Windows will still ask for permission when needed.")}</p>
        </div>
      </div>
      <div className="setup-extra-actions">
        {action("offer", t("Yes, please"), padSaving && i === 0)}
        {action("decline", t("No, I’ll do it later"), padSaving && i === 1)}
      </div>
    </section>;
  } else if (id === "start") {
    const config = startupStage === "options";
    const selectById = (id: string) => {
      setIndex(choices.findIndex((choice) => choice.id === id));
    };
    const optionToggle = (id: string, label: string, checked: boolean, icon: string) => {
      const option = focus(id);
      // Aster's shared row, as in Settings: icon, label, switch; the focus is the row's own.
      return <motion.button type="button" className={`aster-row setup-gaming-row${option.className ? " is-focused" : ""}`}
        role="switch" aria-checked={checked}
        data-startup-choice={id} onFocus={() => selectById(id)} onClick={option.onClick} variants={piece}>
        <SettingsShortcutIcon id={icon} /><span>{label}</span><span className={`switch${checked ? " on" : ""}`} aria-hidden="true"><span /></span>
      </motion.button>;
    };

    // 165, measured in R121: the layout classes switched with the press, so the stage still fading out
    // took the next stage's spacing (+33 px) and the column re-centred under it. They follow the stage
    // on screen, which changes only once the old one has gone.
    const shownConfig = startupShown === "options";
    content = <section className={`setup-extra setup-gaming-mode${shownConfig ? " setup-gaming-config" : " setup-two-choice"}`}
      inert={startupProcesses} data-startup-stage={startupShown}>
      <motion.div className="setup-extra-heading setup-guided-heading" variants={piece}>
        <div className="setup-guide-slot is-start" aria-hidden="true" />
        <div className="setup-guide-say" aria-hidden="true" />
      </motion.div>
      {/* Request 160: title and body leave and arrive as one block. Before, the title faded in on its own while the
          body was still waiting, then the page re-centred around the new body and the visible title jumped 26 px. */}
      <AnimatePresence initial={false} mode="wait" onExitComplete={() => setStartupShown(startupStage)}>
        <motion.div key={startupStage} className="setup-startup-stage" variants={startupStageMotion(!!reducedMotion)} initial="enter" animate="show" exit="exit"
          onAnimationComplete={(phase) => { if (phase === "show") setStartupReady(startupStage); }}>
          <h1 className="setup-startup-title">{t(config ? "Gaming Mode" : "Startup mode")}</h1>
          <motion.div className="setup-startup-body" variants={startupBodyMotion(!!reducedMotion)}>
          {config ? <>
            <motion.div className="setup-gaming-options" role="group" aria-label={t("Gaming Mode")} variants={groupMotion}>
              {optionToggle("stream", t("Start installed Sunshine and streaming services"), gamingOptions.gamingStreamServices !== false, "gaming-stream-services")}
              {optionToggle("game-bar", t("Open Xbox Game Bar with Home in Xbox games"), !!gamingOptions.xboxGameBar, "xbox-game-bar")}
              {optionToggle("pointer", t("Hide the idle pointer in Gaming Mode"), pointerDimming, "gaming-hide-pointer")}
            </motion.div>
            <AnimatePresence initial={false} mode="popLayout">
              {pointerDimming && <motion.div className="setup-gaming-delay" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
                exit={{ opacity: 0 }} transition={{ duration: reducedMotion ? 0 : .16, ease }}>
                <PreferenceDropdown id="startup-pointer-delay" label={t("Pointer inactivity delay")}
                  selected={String(pointerDelayMs)} options={pointerDelays.map((ms) => ({ id: String(ms), label: t("{n} ms", { n: ms }) }))}
                  open={pointerDelayOpen} focused={!!focus("pointer-delay").className} optionFocus={pointerDelayFocus}
                  onOpen={focus("pointer-delay").onClick} onFocus={() => selectById("pointer-delay")}
                  onFocusOption={setPointerDelayFocus} onSelect={selectPointerDelay} onDismiss={() => setPointerDelayOpen(false)}
                  trigger={(attributes) => <button type="button" {...attributes} data-startup-choice="pointer-delay"
                    className={`aster-row setup-gaming-row${focus("pointer-delay").className && !pointerDelayOpen ? " is-focused" : ""}`}>
                    <SettingsShortcutIcon id="gaming-pointer-delay" /><span>{t("Pointer inactivity delay")}</span>
                    <span className="setup-gaming-delay-value aster-row-value">{pointerDelayMs} ms
                      <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="m5 7 5 5 5-5" /></svg>
                    </span>
                  </button>} />
              </motion.div>}
            </AnimatePresence>
            <motion.div className="setup-gaming-secondary" variants={groupMotion} layout={reducedMotion ? false : "position"}>
              <motion.button type="button" variants={piece} data-startup-choice="processes"
                className={`aster-row setup-gaming-row${focus("processes").className ? " is-focused" : ""}`}
                onFocus={() => selectById("processes")} onClick={focus("processes").onClick}>
                <SettingsShortcutIcon id="gaming-startup-apps" /><span>{t("Processes to start in Gaming Mode")}</span>
                <svg className="setup-gaming-row-open" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="m8 5 5 5-5 5" /></svg>
              </motion.button>
            </motion.div>
          </> : <>
          <motion.div className="setup-startup-open" variants={groupMotion}>
            {optionToggle("open", t("Open Aster when the PC starts"), startupOpen, "startup-open")}
          </motion.div>
          <motion.div className="setup-startup-cards" role="group" aria-label={t("Startup mode")} aria-busy={startupMode.reading || undefined}
            data-locked={startupOpen ? undefined : ""} inert={!startupOpen} variants={groupMotion}>
            {modeChoices.map(([option, label, detail]) => {
              const f = focus(option);
              return <motion.div key={option} className="setup-startup-choice" variants={piece}>
                <ModeIcon mode={option} />
                <SetupAction data-startup-mode={option} aria-pressed={startupGaming === (option === "gaming")}
                  focused={!!f.className} onFocus={() => selectById(option)} onClick={f.onClick}>
                  {t(label)}<StartupCheck />
                </SetupAction>
                <small>{t(detail)}</small>
              </motion.div>;
            })}
          </motion.div></>}
          {!config && startupMode.failed && <small role="status">
            {t("Could not read the mode configured for Windows sign-in")}
          </small>}
          <motion.div className="setup-gaming-actions" variants={groupMotion} layout={reducedMotion ? false : "position"}>
            {action("next", t("Continue"), startupBusy || startupOpen && startupGaming === undefined)}
          </motion.div>
          </motion.div>
        </motion.div>
      </AnimatePresence>
    </section>;
  } else {
    const instruction = t("Press {button} to start", { button: "{gesture}" });
    const [before, after] = instruction.split("{gesture}");
    const play = focus("play");
    content = <>
      <motion.div className="setup-final setup-final-guide" animate={{ opacity: launching ? 0 : 1 }}
        transition={{ duration: reducedMotion ? .12 : .16, ease }}>
        <h1 className="setup-sr-only">{t("All set")}</h1>
        <div className="setup-guide-slot is-wordmark" aria-hidden="true" />
        <MotionSetupAction compact className="setup-press" focused={!!play.className} onClick={play.onClick}
          aria-label={t("Press {button} to start", { button: "A" })}
          initial={reducedMotion ? false : { opacity: 0, y: 12 }} animate={{ opacity: 1, y: 0 }}
          transition={{ delay: reducedMotion ? 0 : 1.6, duration: reducedMotion ? 0 : .6, ease }}>
          <span className="setup-press-pulse">{before}<Glyph b="a" size={1.4} />{after}</span>
        </MotionSetupAction>
      </motion.div>
    </>;
  }

  useInput(
    (a) => {
      if (useStore.getState().setupStep === null) return false;
      if (busy || restoreBackup || flow || extra) return "silent";
      if (id === "language") {
        // Restoring a backup is on Start/Options (hint before «A Select»), not a button on the step.
        if (a === "menu") return setRestoreBackup(true);
        if (a === "down" || a === "up") return "edge";
        if (a === "left" || a === "right") {
          const target = languageIndex + (a === "left" ? -1 : 1);
          return !backupFocused && LANGUAGE_ORDER[target] ? setLanguageIndex(target) : "edge";
        }
      }
      if (id === "start" && pointerDelayOpen) {
        if (a === "b") { setPointerDelayOpen(false); return "silent"; }
        if (a === "a") { selectPointerDelay(pointerDelayFocus); return "silent"; }
        if (a === "up" || a === "down") {
          const selected = pointerDelays.findIndex((ms) => String(ms) === pointerDelayFocus);
          const next = pointerDelays[selected + (a === "up" ? -1 : 1)];
          return next ? setPointerDelayFocus(String(next)) : "edge";
        }
        return "silent";
      }
      if (id === "start" && startupStage === "modes" && !matchMedia("(max-width: 550px)").matches) {
        // The switch, then the two modes side by side (only while it is on), then Continue.
        const at = choices[i]?.id;
        const to = (name: string) => setIndex(choices.findIndex((choice) => choice.id === name));
        const mode = desktopMode ? "desktop" : "gaming";
        if (a === "down") return at === "open" ? to(startupOpen ? mode : "next") : at === "next" ? "edge" : to("next");
        if (a === "up") return at === "open" ? "edge" : at === "next" && startupOpen ? to(mode) : to("open");
        if (a === "left" || a === "right") {
          if (at === "desktop" && a === "right") return to("gaming");
          if (at === "gaming" && a === "left") return to("desktop");
          return "edge";
        }
      }
      if ((id === "coverShape" || id === "emulationCoverShape") && !matchMedia("(max-width: 550px)").matches) {
        if (a === "down") return i < 2 ? setIndex(2) : "edge";
        if (a === "up") return i === 2 ? setIndex(id === "emulationCoverShape" ? (emulationCover === "square" ? 1 : 0) : coverShape === "square" ? 0 : 1) : "edge";
        if (a === "left" || a === "right") {
          const target = a === "left" ? 0 : 1;
          return i < 2 && i !== target ? setIndex(target) : "edge";
        }
      }
      if (id === "start" && startupStage === "options") {
        if (a === "b") {
          setStartupStage("modes");
          setIndex(2);
          return;
        }
        if (a === "up" || a === "down" || a === "left" || a === "right") {
          if (a === "left" || a === "right") return "edge";
          const target = i + (a === "up" ? -1 : 1);
          return choices[target] ? setIndex(target) : "edge";
        }
      }
      if (id === "appearance" && appearanceStage === "theme") {
        const themeIndex = appearanceTheme === "light" ? 1 : 0;
        if (a === "down") return i < 2 ? setIndex(2) : "edge";
        if (a === "up") return i === 2 ? setIndex(themeIndex) : "edge";
        if (a === "left" || a === "right") return i < 2 && i !== (a === "left" ? 0 : 1) ? setIndex(a === "left" ? 0 : 1) : "edge";
      }
      if (id === "appearance" && appearanceStage === "accent") {
        if (a === "b") {
          setCarouselPupil(false);
          setAppearanceStage("theme");
          setIndex(appearanceTheme === "light" ? 1 : 0);
          return;
        }
        if (a === "down" || a === "up") return "edge";
        // The carousel turns: the colour beside the eye slides into it.
        if (a === "left" || a === "right") {
          if (i !== 0) return "edge";
          pickAccent(accentIndex + (a === "left" ? -1 : 1));
          return;
        }
      }
      // One list per step, in reading order: both axes walk it, whatever its shape on screen.
      if (a === "up" || a === "left") return i > 0 ? setIndex(i - 1) : "edge";
      if (a === "down" || a === "right") return i < choices.length - 1 ? setIndex(i + 1) : "edge";
      if (a === "a") {
        activate(choices[i]);
        return "silent";
      }
      if (a === "b") return step > 0 ? go(step - 1) : "edge";
      if (a === "y" && canSkip) return next();
      // Nothing under setup takes input: no tabs, menu or search until it's done.
      return "silent";
    },
    Layer.setup,
    interactive,
  );
  const hints: Hint[] = busy ? [] : id === "done" ? [["a", "Let's start"], ["b", "Back"]] : [["a", "Select"]];
  if (!busy && id === "language") hints.unshift(["menu", "Restore Aster backup", false, true]);
  if (!busy && step > 0 && id !== "done") hints.push(["b", "Back"]);
  if (!busy && !pointerDelayOpen && canSkip) hints.push(["y", "Skip", true]);
  useHints(id === "done" ? [] : hints, Layer.setup, interactive && !flow && !restoreBackup && !extra, previewLanguage);
  const chosenAccent = id === "appearance" ? appearanceAccent : settings?.aster?.accent ?? DEFAULT_ACCENT;
  const setupAccent = chosenAccent || visibleAccent;

  // ---- Aster, the guide: where it stands, what it says, what it plays with.
  const guideKey: GuideKey = id === "appearance" ? `appearance-${appearanceStage}` : id;
  // The emulation step names its screen and, after a colon, what it is doing there: the screen places Aster, the rest only changes its line.
  const emulationScene = emulationGuide?.split(":")[0] ?? null;
  const guideSlot = guideKey === "emulation" && !emulationGuide ? null
    : guideKey === "emulation" && emulationScene === "emulation-search" ? EMULATION_SEARCH_SLOT : GUIDE_SLOTS[guideKey] ?? null;
  // Andrea, 17 Dec: running through the languages (or the accent colours) started a line for each one, and
  // their voices piled up. The bubble changes only once the focus has rested for half a second.
  const [restingLanguage, setRestingLanguage] = useState(previewLanguage);
  useEffect(() => {
    if (!previewLanguage) return;
    const timer = window.setTimeout(() => setRestingLanguage(previewLanguage), BUBBLE_REST_MS);
    return () => window.clearTimeout(timer);
  }, [previewLanguage]);
  const [restingAccent, setRestingAccent] = useState(accentIndex);
  const choosingAccent = guideKey === "appearance-accent";
  useEffect(() => {
    // Off the colour stage it follows at once, so the stage opens on the colour under focus.
    if (!choosingAccent) { setRestingAccent(accentIndex); return; }
    const timer = window.setTimeout(() => setRestingAccent(accentIndex), BUBBLE_REST_MS);
    return () => window.clearTimeout(timer);
  }, [accentIndex, choosingAccent]);
  const speech = (previewLanguage && restingLanguage) ?? current;
  const lines = id === "language"
    ? [tIn(speech, "Hi, welcome to Aster!"), tIn(speech, "Choose your language.")]
    : guideKey === "appearance-accent" ? accentLines(appearanceAccents[restingAccent]?.[0] ?? "Yellow")
    : guideLines(id === "start" && startupShown === "options" ? "start-options" : id === "emulation" && emulationGuide ? emulationGuide : guideKey);
  const reduced = !!reducedMotion;
  const scene = ({ focus: look }: { focus?: { x: number; y: number } }): ReactNode => {
    switch (guideKey) {
      case "language": return <GreetScene reduced={reduced} focus={look} chosen={languageChosen} />;
      case "appearance-theme": return <ThemeScene reduced={reduced} theme={appearanceTheme} />;
      case "appearance-accent": return <AccentScene reduced={reduced} accent={appearanceAccent} />;
      case "artwork": return <CoversScene reduced={reduced} />;
      case "iidb": return <CatalogScene reduced={reduced} />;
      case "start": return <StartScene reduced={reduced}
        mode={startupStage === "options" || choices[i]?.id === "gaming" || choices[i]?.id !== "desktop" && startupOpen && !desktopMode ? "gaming" : "desktop"} />;
      case "folders": return <FolderScene reduced={reduced} />;
      case "music": return <MusicScene beatRef={beat} reduced={reduced} focus={look} />;
      case "streaming": return <ScreenScene reduced={reduced} side="right" />;
      case "discord": return <ChatScene reduced={reduced} />;
      case "weather": return <WeatherScene reduced={reduced} />;
      case "news": return <NewsScene reduced={reduced} side="right" />;
      case "done": return <FarewellScene reduced={reduced} />;
      default: return null;
    }
  };

  // The screen's layout classes follow the step on screen: while a step fades out it keeps its own
  // layout (column width, guided or not), and the next one's applies once it is gone. Switching them
  // at once re-laid the leaving step (e.g. Discord's line wrapping onto two rows as it went).
  const rootClass = (id === "done" ? "setup is-welcome" : extra || id === "start" ? "setup has-extra" : id === "appearance" ? "setup is-appearance setup-preview-" + appearanceTheme : "setup")
    + (guideSlot ? " has-guide" : "");
  const latestLayout = useRef({ id, rootClass });
  latestLayout.current = { id, rootClass };
  const [shownLayout, setShownLayout] = useState({ id, rootClass });
  // The leaving step keeps its classes as they last were, not as they were when it came in: a theme
  // picked on Appearance (setup-preview-light) must hold while the step fades, or the stale
  // setup-preview-dark of its arrival faded the whole screen to black on the way out.
  const leavingClass = useRef(rootClass);
  if (shownLayout.id === id) leavingClass.current = rootClass;
  const layoutClass = shownLayout.id === id ? rootClass : leavingClass.current;

  return (
    <motion.div
      inert={!interactive}
      ref={setupRoot} onFocusCapture={(event) => { previousFocus.current = event.target; }}
      lang={previewLanguage}
      className={layoutClass}
      style={{ "--setup-accent": setupAccent } as CSSProperties}
      // Automatic accent: the pupil and every accent of the setup cycle through the spectrum, as in Settings.
      data-automatic-accent={chosenAccent === "" || undefined}
      initial={firstShow && !reducedMotion ? { opacity: 0 } : false} animate={{ opacity: 1, transition: { duration: reducedMotion ? 0 : .36 } }} exit={launching
        // After the last A the screen is already behind the pupil's colour: it goes at once, under it.
        // With reduced motion there's no dive: setup fades out over the Home.
        ? { opacity: 0, transition: { duration: reducedMotion ? .25 : 0 } }
        : { opacity: reducedMotion ? 1 : 0, scale: reducedMotion ? 1 : 1.04, transition: { duration: reducedMotion ? 0 : .5, ease } }}>
      <AnimatePresence initial={false}>
        {id !== "done" && <motion.header key="setup-header" className="setup-top"
          initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reducedMotion ? 0 : .24, ease }}>
          <SetupProgress step={step} count={STEPS.length}
            label={id === "start" && startupStage === "options" ? t("Gaming Mode") : id === "artwork" || id === "retroAchievements" ? STEP_LABEL[id] : id === "appearance" ? (previewLanguage ? tIn(previewLanguage, "Appearance") : t("Appearance"))
              : previewLanguage ? tIn(previewLanguage, STEP_LABEL[id]) : t(STEP_LABEL[id])}
            of={(previewLanguage ? tIn(previewLanguage, "{n} of {total}") : t("{n} of {total}")).replace("{n}", String(step + 1)).replace("{total}", String(STEPS.length))} />
        </motion.header>}
      </AnimatePresence>
      <AnimatePresence initial={enterNow} mode={crossedWelcome ? "sync" : "wait"} onExitComplete={() => { settledStep.current = latestLayout.current.id; setShownLayout(latestLayout.current); }}>
        <motion.main key={id} ref={id === "language" ? languageStep : id === "games" || id === "start" || id === "setupPad" || id === "coverShape" || id === "emulationCoverShape" ? scrollStep : undefined}
          className={`setup-step is-${id}`} inert={id === "language" && restoreBackup}
          variants={stepMotion(!!reducedMotion)} initial="enter" animate={leaving ? "exit" : "show"} exit="exit">
          {content}
        </motion.main>
      </AnimatePresence>
      <SetupGuide sceneKey={id === "emulation" && emulationScene ? emulationScene : guideKey}
        slot={restoreBackup || startupProcesses || folderPicking ? null : guideSlot} lines={lines} lang={speech} scene={scene}
        bubbleKey={id === "start" ? `${guideKey}:${startupShown}` : undefined}
        back={dir.current.back} reduced={reduced} hush={launching} skipTypingWithConfirm={id !== "folders" && id !== "emulation"}
        dot={guideKey === "appearance-accent" && carouselPupil && !reduced && !leaving ? "transparent" : undefined}>
        {(eye) => <AnimatePresence>
          {/* The colours ride over the guide: the chosen one has to sit in front of the eye. */}
          {guideKey === "appearance-accent" && eye && !leaving && <motion.div key="accent-carousel" className="setup-accent-layer"
            initial={{ opacity: 0 }} animate={{ opacity: 1, transition: { duration: reduced ? 0 : .3, delay: reduced ? 0 : .45 } }}
            exit={{ opacity: 0, transition: { duration: reduced ? 0 : .2 } }}>
            <SetupAccentCarousel colors={carouselColors} selected={accentIndex} reduced={reduced}
              smiling={eye.smiling} ownsPupil={carouselPupil && !reduced}
              center={{ x: eye.x + eye.h * 53.8 / 107.6, y: eye.y + eye.h * 56 / 107.6 }}
              pupil={eye.h * 10.5 / 107.6} eyeHalf={eye.h * .52}
              onPick={(n) => { if (interactive && !busy) { setIndex(0); pickAccent(n); } }}
              onConfirm={() => { if (interactive) activate(choices[0]); }} onLanded={landAccent} />
          </motion.div>}
        </AnimatePresence>}
      </SetupGuide>
      {id === "language" && restoreBackup && <div className="setup-backup-panel">
        <AsterBackupPanel restoreOnly onClose={() => setRestoreBackup(false)} onRestore={() => { closeSetup(); toast({ key: "Backup restored" }, "good"); }} />
      </div>}
      <AnimatePresence>{(flow === "steam" || flow === "xbox") &&
        <AccountFlow key={flow} onboarding copy={(flow === "steam" ? steamCopy : xboxCopy)(accounts)} onChange={(a) => useStore.setState({ accounts: a })} onClose={() => setFlow(null)} />}</AnimatePresence>
      {id === "start" && startupProcesses && <GamingStartupProcesses inputPriority={Layer.modal + 2}
        portalHost={setupRoot.current ?? undefined} onClose={() => setStartupProcesses(false)} />}
      {flow && flow !== "steam" && flow !== "xbox" && <ExternalStoreLink key={flow} provider={flow} initialStatus={externalStores[flow]} onboarding
        onStatus={(status) => setExternalStores((previous) => ({ ...previous, [flow]: status }))}
        onClose={() => setFlow(null)} />}
    </motion.div>
  );
}
