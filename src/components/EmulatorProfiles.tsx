import { byEmulatorLabel, emulatorProfileLabel } from "../emulatorLabel";
import { useEffect, useRef, useState, type ComponentProps } from "react";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { api, isTauri } from "../api";
import { patchAster } from "../aster";
import { emulationBiosSource, emulationPathKey as pathKey, uniqueEmulationRoots } from "../emulationCatalog";
import {
  canInstallEmulator, canInstallPortableEmulator, checkEmulatorBios, checkEmulatorUpdate, createEmulatorProfile, discoverEmulators, emulatorPresets, emuPath, folderOf,
  importEmulatorBios, importEmulatorRoms, installEmulator, openEmulatorSetup, parseRomExtensions, persistEmulatorProfiles as persist, scanEmulatorRoms, updateEmulator, usePortableEmulatorDownload,
  retroArchCorePath, withRetroArchCore,
  type DiscoveredEmulator, type EmulatorBiosStatus, type EmulatorMaintenance, type EmulatorScan, type SavedEmulatorProfile,
} from "../emulator";
import { errorText, locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast, useStore } from "../store";
import { AsterIcon } from "./AsterIcon";
import { ActionConfirmation } from "./ActionConfirmation";
import { DEFAULT_EMULATION_GRAPHICS } from "./EmulationGraphicsControls";
import { FolderPicker } from "./FolderPicker";
import { GuidedEmulationSetup } from "./GuidedEmulationSetup";
import { EmulatorMark } from "./EmulatorMark";
import { EmulatorBiosRequirements } from "./EmulatorBiosRequirements";
import { useScreenEntry } from "../motion";
import { PanelList, type PanelRow, PanelRowAction } from "./PanelList";
import { HintGlyphButton } from "./Hints";
import { PopupCard } from "./SettingsPopup";
import { ScrollingText } from "./ScrollingText";
import { SettingsContext } from "./SettingsContext";
import { TextPrompt } from "./TextPrompt";
import "./emulator-profiles.css";

type Screen = "profiles" | "discover" | "presets" | "edit" | "profile" | "remove" | "review" | "complete";
const emulatorHelpIds: Record<string, string> = {
  root: "emulator-root", detect: "emulator-detect", rescan: "emulator-detect", new: "emulator-new",
  manual: "emulator-new", another: "emulator-new", edit: "emulator-profile-",
  "check-update": "emu-update", update: "emu-update", "official-update": "emu-update",
  name: "emu-name", extensions: "emu-extensions", executable: "emu-executable", "add-argument": "emu-argument",
  install: "emu-install", download: "emu-install", core: "emu-core", advanced: "emu-advanced",
  "bios-folder": "emu-bios", "bios-import": "emu-bios", "bios-default": "emu-bios", "check-bios": "emu-bios",
  "native-config": "emu-official", guide: "emu-official", "open-emulator": "emu-official",
  graphics: "emu-native-settings",
  "choose-folder": "emu-rom-folder", "rom-folder": "emu-rom-folder", "other-folder": "emu-rom-folder", choose: "emu-rom-folder",
  save: "emu-save", "save-import": "emu-save-import", import: "emu-import", keep: "emu-keep", remove: "emu-remove",
  confirm: "emu-confirm", filter: "emu-filter", all: "emu-all", previous: "emu-page",
  finish: "emu-next", guided: "emu-guided",
};

function emulatorHelpId(screen: Screen, id: string) {
  if (screen === "presets") return "emu-preset";
  if (id === "browse-root" || id.startsWith("root:")) return "emulator-root";
  if (id === "next") return screen === "review" ? "emu-page" : "emu-next";
  if (emulatorHelpIds[id]) return emulatorHelpIds[id];
  if (id.startsWith("rom:")) return "emu-rom";
  if (id.startsWith("argument-")) return "emu-argument";
  if (id.startsWith("folder:")) return "emu-rom-folder";
  if (screen === "profiles") return "emulator-profile-";
  return screen === "edit" ? "emu-executable" : "emu-detected";
}
type Browse = "executable" | "core" | "roms" | "draftRoms" | "biosSource" | "biosFile" | "emulationRoot";
const steps = ["Emulator executable", "BIOS and firmware", "ROM folder"] as const;
export const emulatorMaintenanceLabels = {
  notInstalled: "Emulator installation not found", updateAvailable: "Update available", upToDate: "Up to date",
  versionUnknown: "Installed version could not be verified", updated: "Emulator updated", restartRequired: "Restart required",
  manualUpdate: "Update from the official source",
} satisfies Record<EmulatorMaintenance["status"], string>;

export function CoreUpdateConfirmation({ update, close, confirm }: {
  update: EmulatorMaintenance; close: () => void; confirm: () => void;
}) {
  if (update.method !== "melondsds" || update.status !== "updateAvailable" || !update.latestVersion) return null;
  return <ActionConfirmation title={t("Update available")}
    description={`Nintendo DS [melonDS DS] · ${update.installedVersion} → ${update.latestVersion}`}
    confirmLabel={t("Update now")} priority={Layer.modal + 4} showCancel close={close} confirm={confirm} />;
}
type Prompt = { title: string; initial: string; hint: string; select: (value: string) => void };
const perPage = 32;
const emptyProfiles: SavedEmulatorProfile[] = [];
const romToken = /\{(?:rom|romDir|romName)\}/;
const encoded = new TextEncoder();

const setupOverview = {
  profiles: ["collection", "Select an EmuDeck folder or the folder where you keep your ROMs. Aster will help you prepare the emulators and add your games."],
  discover: ["search", "Choose a detected console to check its emulator and games. For a folder Aster could not identify, choose the console yourself."],
  presets: ["gamepad", "Select the console your games were made for. Aster will use the corresponding emulator to open them."],
  executable: ["emulator", "Aster checks for the emulator on this PC. When it is missing, you can install it from a supported source or select it yourself."],
  firmware: ["memoryModule", "Some consoles need their own system files before games can run. Use the firmware or BIOS files you already have."],
  romFolder: ["collection", "Select the folder containing the games for this console so Aster can show you exactly what it can import."],
  review: ["setupChecklist", "Choose which games to add. Aster keeps your ROMs in their original folders."],
  complete: ["library", "You can configure another console now or finish setting up Aster."],
} as const;

function SetupEmulatorIllustration({ scene, detail }: { scene: keyof typeof setupOverview; detail?: string }) {
  const [icon, copy] = setupOverview[scene];
  return <aside className="emulation-setup-guide">
    <div className={'emulation-setup-art is-' + scene} aria-hidden="true">
      <span className="emulation-setup-icon"><AsterIcon name={icon} /></span>
      <span className="emulation-setup-side is-first"><AsterIcon name={scene === "profiles" ? "gamepad" : "collection"} /></span>
      <span className="emulation-setup-side is-second"><AsterIcon name={scene === "complete" ? "gamepad" : "library"} /></span>
    </div>
    <p>{t(copy)}</p>
    {detail && <small>{detail}</small>}
  </aside>;
}

function EmulatorScreen(props: ComponentProps<typeof PanelList>) {
  const present = useIsPresent();
  const portableDownload = usePortableEmulatorDownload();
  return <PanelList {...props} active={present && props.active} inputPriority={portableDownload ? Layer.modal - .5 : props.inputPriority} />;
}

function relativePath(path: string, folder: string) {
  const prefix = folder.replace(/[\\/]+$/, "");
  if (!path.toLowerCase().startsWith(prefix.toLowerCase()) || !/[\\/]/.test(path[prefix.length] ?? "")) return path;
  return path.slice(prefix.length + 1);
}

function withDetectedExecutable(profile: SavedEmulatorProfile, emulator: DiscoveredEmulator): SavedEmulatorProfile {
  return { ...profile, executable: emulator.executable,
    folder: profile.folder ?? (emulator.romFolders.length === 1 ? emulator.romFolders[0] : undefined) };
}

export type EmulatorEntry = "presets" | "discover" | "folder" | "custom" | { profile: string; focusGraphics?: boolean };

export function EmulatorProfiles({ onClose, onContinue = onClose, onboarding = false, entry, onGraphics }: {
  onClose: () => void; onContinue?: () => void; onboarding?: boolean; entry?: EmulatorEntry; onGraphics?: (id: string) => void;
}) {
  const profiles = useStore((state) => state.settings?.aster?.emulatorProfiles ?? emptyProfiles);
  const emulationRoot = useStore((state) => state.settings?.aster?.emulationRoot);
  const configuredRoots = useStore((state) => state.settings?.aster?.emulation?.roots);
  const savedRoots = uniqueEmulationRoots([...(configuredRoots ?? []), emulationRoot ?? ""]);
  const preferredRoot = emulationRoot || (savedRoots.length === 1 ? savedRoots[0] : undefined);
  const [screen, setScreen] = useState<Screen>(typeof entry === "object" ? "profile" : entry === "folder" ? "discover"
    : entry === "custom" ? "edit" : entry ?? "profiles");
  const [id, setId] = useState(typeof entry === "object" ? entry.profile : "");
  const [draft, setDraft] = useState<SavedEmulatorProfile | null>(() =>
    entry === "custom" ? createEmulatorProfile(emulatorPresets.find((preset) => preset.id === "custom")!) : null);
  const [step, setStep] = useState(0);
  const [advanced, setAdvanced] = useState(false);
  const [guided, setGuided] = useState(false);
  const [discovery, setDiscovery] = useState<Awaited<ReturnType<typeof discoverEmulators>>>();
  const [candidates, setCandidates] = useState<DiscoveredEmulator[]>([]);
  const [suggestions, setSuggestions] = useState<string[]>([]);
  const [browse, setBrowse] = useState<Browse | null>(entry === "folder" ? "emulationRoot" : null);
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [issue, setIssue] = useState("");
  const [result, setResult] = useState<EmulatorScan | null>(null);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [folder, setFolder] = useState("");
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(0);
  const [working, setWorking] = useState<"scan" | "discover" | "import" | "save" | "maintenance" | "bios-import" | null>(null);
  const [onboardingFolder, setOnboardingFolder] = useState<string>();
  const [scannedRoot, setScannedRoot] = useState<string | null>();
  const [importedCount, setImportedCount] = useState<number>();
  const [installing, setInstalling] = useState(false);
  const [maintenance, setMaintenance] = useState<EmulatorMaintenance>();
  const [confirmCore, setConfirmCore] = useState<string>();
  const [bios, setBios] = useState<EmulatorBiosStatus>();
  const [biosChecking, setBiosChecking] = useState(false);
  const [biosAttempt, setBiosAttempt] = useState(0);
  const currentOp = useRef(0);
  const committing = useRef(false);
  const liveDraft = useRef(draft);
  liveDraft.current = draft;
  const editOrigin = useRef<"presets" | "discover" | "profile">("presets");
  const firstEditStep = useRef(0);
  const presetsOrigin = useRef<"profiles" | "discover">("profiles");
  const presetFocus = useRef<string | undefined>(undefined);
  const discoverFocus = useRef<string | undefined>(undefined);
  const reduced = useReducedMotion();
  useEffect(() => () => { currentOp.current++; }, []);

  const profile = profiles.find((entry) => entry.id === id);
  const inEmulationRoot = (paths: string[]) => scannedRoot
    ? paths.filter((path) => pathKey(path) === pathKey(scannedRoot) || pathKey(path).startsWith(pathKey(scannedRoot) + "\\"))
    : paths;
  const detected = (discovery?.emulators ?? []).flatMap((emulator) => {
    const romFolders = inEmulationRoot(emulator.romFolders);
    return !scannedRoot || romFolders.length ? [{ ...emulator, romFolders }] : [];
  });
  const detectedPlatforms = (discovery?.romPlatforms ?? []).filter(({ folder }) => inEmulationRoot([folder]).length > 0);
  const emulationScope = scannedRoot === null ? undefined : scannedRoot ?? preferredRoot;
  const offeredRoots = uniqueEmulationRoots([...savedRoots, ...(discovery?.emulationRoots ?? [])]);
  const biosFolders = discovery?.biosFolders ?? [];
  const selectedPreset = emulatorPresets.find((entry) => entry.id === (draft ?? profile)?.preset);
  const label = (profile?: SavedEmulatorProfile | null) => profile?.name || t("Custom emulator");
  const open = (next: Screen) => { if (entry && next === "profiles") return onClose(); setScreen(next); setIssue(""); };
  const edit = (value: SavedEmulatorProfile, origin: typeof editOrigin.current, folders: string[] = [], initialStep = 0) => {
    editOrigin.current = origin;
    firstEditStep.current = initialStep;
    setSuggestions(folders);
    setDraft(value);
    setStep(initialStep);
    setAdvanced(false);
    setCandidates([]);
    setBios(undefined);
    setMaintenance(undefined);
    open("edit");
  };
  const updateDraft = (changes: Partial<SavedEmulatorProfile>) => {
    setIssue("");
    setDraft((current) => current ? { ...current, ...changes } : current);
  };
  const enterText = (title: string, initial: string, select: (value: string) => void, hint = "") => {
    setPrompt({ title: t(title), initial, select, hint });
  };
  const official = (url: string) => void api.openUrl(url).catch((error) => toast(errorText(error), "warn"));
  const selectedExecutable = draft?.executable ?? profile?.executable;
  const draftBios = draft?.biosFolder;
  const savedBios = profile?.biosFolder;
  const biosFolder = draft ? draftBios : savedBios;
  const platform = (draft ?? profile)?.platform;
  const core = selectedPreset?.id === "retroarch" ? retroArchCorePath((draft ?? profile)?.arguments) : undefined;
  const launchArguments = selectedPreset?.id === "retroarch" ? (draft ?? profile)?.arguments : undefined;
  const biosSource = emulationBiosSource(biosFolders, offeredRoots, (draft ?? profile)?.folder ?? emulationScope);
  // Andrea, 10 Dec (E82): «Edit profile» from Settings is one page, no steps: executable, options, BIOS.
  // It saves by itself on the way out; the ROM folders belong to the library, not to an emulator.
  const flatEdit = screen === "edit" && !onboarding;
  const biosScreen = screen === "edit" && (step === 1 || flatEdit) || screen === "profile";
  const detectPreset = screen === "edit" && (step === 0 || flatEdit) && !selectedExecutable ? selectedPreset?.id : undefined;
  useEffect(() => {
    if (!isTauri || !detectPreset || detectPreset === "custom") return;
    let active = true;
    void discoverEmulators(emulationScope).then((result) => {
      if (!active) return;
      setDiscovery(result);
      const matches = result.emulators.filter((entry) => entry.preset === detectPreset);
      if (matches.length !== 1) { setCandidates(matches); return; }
      const match = matches[0];
      setDraft((current) => current?.preset === detectPreset && !current.executable ? withDetectedExecutable(current, match) : current);
      setSuggestions(match.romFolders);
    }, () => {});
    return () => { active = false; };
  }, [detectPreset, emulationScope]);
  useEffect(() => {
    setBios(undefined);
    if (!biosScreen || !isTauri || !selectedPreset || !selectedExecutable) { setBiosChecking(false); return; }
    let active = true;
    setBiosChecking(true);
    void checkEmulatorBios(selectedPreset.id, selectedExecutable, biosFolder, { platform, core, sourceFolder: biosSource, arguments: launchArguments }).then((result) => {
      if (active) setBios(result);
    }, (error) => { if (active) setIssue(errorText(error)); }).finally(() => { if (active) setBiosChecking(false); });
    return () => { active = false; };
  }, [biosScreen, biosAttempt, biosFolder, selectedExecutable, selectedPreset, platform, core, biosSource, launchArguments]);

  const checkUpdates = async (apply = false) => {
    if (!selectedPreset || committing.current) return;
    committing.current = true;
    setWorking("maintenance"); setIssue("");
    try {
      const version = maintenance?.method === "melondsds" ? maintenance.latestVersion : undefined;
      setMaintenance(await (apply
        ? updateEmulator(selectedPreset.id, selectedExecutable || undefined, version)
        : checkEmulatorUpdate(selectedPreset.id, selectedExecutable || undefined)));
    } catch (error) { setIssue(errorText(error)); }
    finally { committing.current = false; setWorking(null); }
  };
  const setupEmulator = () => {
    if (selectedExecutable) void openEmulatorSetup(selectedExecutable, launchArguments).catch((error) => setIssue(errorText(error)));
  };
  const rescanExecutable = async () => {
    if (!selectedPreset || !draft || committing.current) return;
    committing.current = true;
    setWorking("maintenance"); setIssue("");
    try {
      const result = await discoverEmulators(emulationScope);
      setDiscovery(result);
      const matches = result.emulators.filter(({ preset }) => preset === selectedPreset.id);
      if (matches.length === 1) {
        updateDraft(withDetectedExecutable(draft, matches[0]));
        setSuggestions(matches[0].romFolders);
      } else if (matches.length) setCandidates(matches);
      else setIssue(t("No installed emulators detected"));
    } catch (error) { setIssue(errorText(error)); }
    finally { committing.current = false; setWorking(null); }
  };
  const installPreset = async () => {
    if (!selectedPreset || !draft || installing) return;
    const { id: preset } = selectedPreset;
    const draftId = draft.id;
    const active = () => liveDraft.current?.id === draftId;
    setInstalling(true); setIssue("");
    try {
      await installEmulator(preset, !!onboarding);
      if (!active() || liveDraft.current?.executable) return;
      const result = await discoverEmulators(emulationScope);
      if (!active() || liveDraft.current?.executable) return;
      setDiscovery(result);
      const matches = result.emulators.filter((entry) => entry.preset === preset);
      if (matches.length === 1) {
        const match = matches[0];
        setSuggestions(match.romFolders);
        setDraft((current) => current?.id === draftId && !current.executable ? withDetectedExecutable(current, match) : current);
        if (onboarding && preset !== "retroarch") setStep(1);
      } else if (matches.length) setCandidates(matches);
      else setIssue(t("Installation finished. Choose the executable to continue."));
    } catch (error) { if (active()) setIssue(errorText(error)); }
    finally { setInstalling(false); }
  };
  const importBios = async (file: string) => {
    if (!selectedPreset || !selectedExecutable || committing.current) return;
    committing.current = true;
    setWorking("bios-import"); setIssue("");
    try { setBios(await importEmulatorBios(selectedPreset.id, selectedExecutable, biosFolder, file, { platform, core, sourceFolder: biosSource, arguments: launchArguments })); }
    catch (error) { setIssue(errorText(error)); }
    finally { committing.current = false; setWorking(null); }
  };

  const detect = async (root?: string) => {
    const request = ++currentOp.current;
    open("discover");
    setWorking("discover");
    try {
      let scope = root ?? preferredRoot;
      const result = await discoverEmulators(scope).catch(error => {
        if (root || !scope || currentOp.current !== request || errorText(error) !== t("Choose a local emulation folder")) throw error;
        scope = undefined;
        return discoverEmulators();
      });
      if (currentOp.current === request) {
        setDiscovery(result);
        const recognized = !!root && (result.emulationRoots?.some((path) => pathKey(path) === pathKey(root)) ||
          result.romPlatforms?.some(({ folder }) => pathKey(folder) === pathKey(root) || pathKey(folder).startsWith(pathKey(root) + "\\")));
        setScannedRoot(scope ? root : null);
        if (!root && preferredRoot && !scope) setIssue(t("The last emulation folder is unavailable."));
        if (onboarding) {
          setOnboardingFolder(root && !recognized ? root : undefined);
          if (root && !recognized) {
            presetsOrigin.current = "profiles";
            open("presets");
          }
        }
        if (root && (!onboarding || recognized)) {
          const current = useStore.getState().settings?.aster;
          const emulation = current?.emulation;
          const roots = uniqueEmulationRoots([...(emulation?.roots ?? []), current?.emulationRoot ?? "", root]);
          void patchAster({ emulationRoot: root, emulation: { ...DEFAULT_EMULATION_GRAPHICS, ...emulation, roots } })
            .catch(() => {
              if (currentOp.current === request) setIssue(t("Could not save settings"));
            });
        }
      }
    } catch (error) {
      if (currentOp.current === request) setIssue(errorText(error));
    } finally {
      if (currentOp.current === request) setWorking(null);
    }
  };
  useEffect(() => { if (entry === "discover") void detect(); }, [entry]);

  const useDetected = (emulator: DiscoveredEmulator) => {
    const preset = emulatorPresets.find((entry) => entry.id === emulator.preset);
    if (!preset) return;
    discoverFocus.current = emulator.executable;
    const saved = profiles.find((entry) => entry.preset === preset.id &&
      pathKey(entry.executable) === pathKey(emulator.executable));
    const initial = saved ?? createEmulatorProfile(preset);
    const value = withDetectedExecutable({ ...initial, folder: onboardingFolder ?? (scannedRoot ? undefined : initial.folder) }, emulator);
    const startAtFirmware = onboarding && preset.id !== "retroarch"
      && emuPath(value.executable, "exe");
    edit(value, "discover", emulator.romFolders, startAtFirmware ? 1 : 0);
  };

  const validateDraft = () => {
    if (!draft) return false;
    if (!draft.name.trim() || encoded.encode(draft.name).length > 160 || !emuPath(draft.executable, "exe") || (draft.kind === "files" && !draft.extensions.length)) {
      setIssue(t("Enter a profile name, emulator executable and ROM formats.")); return false;
    }
    if (draft.preset === "retroarch" && !retroArchCorePath(draft.arguments)) { setIssue(t("Choose a RetroArch core.")); return false; }
    if (draft.arguments.length > 24 || draft.arguments.some((arg) => encoded.encode(arg).length > 1024 || /\p{Cc}/u.test(arg))) {
      setIssue(t("Shorten the launch arguments.")); return false;
    }
    if (!draft.arguments.some((arg) => romToken.test(arg))) { setIssue(t("Add a launch argument using a ROM placeholder.")); return false; }
    return true;
  };
  const skipTo = (next: number) => {
    if (step === 0 && !validateDraft()) return;
    setIssue("");
    setAdvanced(false);
    setStep(next);
  };
  // E79: LB and RB move between the steps, as the tabs everywhere in Aster.
  const goToStep = (next: number) => {
    if (next === step) return;
    if (next < firstEditStep.current || next >= steps.length) return "edge" as const;
    if (next > step) skipTo(next); else { setIssue(""); setAdvanced(false); setStep(next); }
  };
  useInput((action) => {
    if (action !== "lb" && action !== "rb") return false;
    return goToStep(step + (action === "lb" ? -1 : 1));
  }, Layer.modal + 1, screen === "edit" && onboarding && !browse && !prompt && !working);
  const save = async (importAfter = false) => {
    if (!draft || committing.current) return;
    if (!validateDraft()) { setStep(0); return; }
    committing.current = true;
    setWorking("save");
    let saved = false;
    try {
      await persist((latest) => latest.some((entry) => entry.id === draft.id)
        ? latest.map((entry) => entry.id === draft.id
          ? { ...draft, graphicsOverride: entry.graphicsOverride, audioLayoutOverride: entry.audioLayoutOverride, pspRenderScale: entry.pspRenderScale, pspTexture: entry.pspTexture, dolphinAnisotropy: entry.dolphinAnisotropy, pcsx2TextureFilter: entry.pcsx2TextureFilter, duckstationTextureFilter: entry.duckstationTextureFilter } : entry)
        : [...latest, draft]);
      saved = true;
      setId(draft.id); setDraft(null);
      setImportedCount(undefined);
      open(onboarding && !importAfter ? "complete" : "profile");
    } catch (error) { setIssue(errorText(error)); }
    finally { committing.current = false; setWorking(null); }
    if (saved && importAfter && draft.folder) void scan(draft.folder, draft);
  };
  const remove = async () => {
    if (!profile || committing.current) return;
    committing.current = true;
    setWorking("save");
    try {
      await persist((items) => items.filter((entry) => entry.id !== profile.id));
      setId(""); open("profiles");
    } catch (error) { setIssue(errorText(error)); }
    finally { committing.current = false; setWorking(null); }
  };

  const scan = async (path: string, target = profile) => {
    if (!target) return;
    const request = ++currentOp.current;
    setFolder(path); setQuery(""); setPage(0); setResult(null); setChosen(new Set());
    open("review"); setWorking("scan");
    try {
      const found = await scanEmulatorRoms(path, target);
      if (currentOp.current !== request) return;
      setResult(found);
      const missing = new Set(found.missingParts);
      setChosen(new Set(found.roms.map((entry) => entry.path).filter((path) => !missing.has(path))));
    } catch (error) { if (currentOp.current === request) setIssue(errorText(error)); }
    finally { if (currentOp.current === request) setWorking(null); }
  };
  const importRoms = async () => {
    if (!profile || !result || !chosen.size || committing.current) return;
    const paths = result.roms.filter((entry) => chosen.has(entry.path)).map((entry) => entry.path);
    committing.current = true;
    setWorking("import"); setIssue("");
    try {
      const before = new Set(useStore.getState().games.map((game) => game.id));
      const games = await importEmulatorRoms(folder, profile, paths);
      useStore.setState({ games });
      const addedCount = games.filter((game) => !before.has(game.id)).length;
      if (onboarding) setImportedCount(addedCount);
      else toast(t(addedCount ? "Games added to your library" : "Library updated"));
      try { await persist((items) => items.map((entry) => entry.id === profile.id ? { ...entry, folder } : entry)); }
      catch { toast(t("Could not save settings"), "warn"); }
      open(onboarding ? "complete" : "profile");
    } catch (error) { setIssue(errorText(error)); }
    finally { committing.current = false; setWorking(null); }
  };

  const back = () => {
    if (committing.current) return;
    setIssue("");
    if (screen === "profiles") return onClose();
    if (onboarding && screen === "complete") return onContinue();
    if (screen === "edit") {
      if (advanced) return setAdvanced(false);
      if (flatEdit && draft) {
        if (validateDraft()) return void save();
        toast(t("Enter a profile name, emulator executable and ROM formats."), "warn");
        setDraft(null);
        return setScreen(editOrigin.current);
      }
      if (step > firstEditStep.current) return setStep(step - 1);
      if (entry === "custom") return onClose();
      setDraft(null);
      return setScreen(editOrigin.current);
    }
    if (screen === "review" || screen === "discover") { currentOp.current++; setWorking(null); }
    if (screen === "presets" && (onboarding || presetsOrigin.current === "discover")) return setScreen(presetsOrigin.current);
    open(screen === "remove" || screen === "review" ? "profile" : "profiles");
  };
  const toggle = (path: string) => setChosen((prior) => {
    const updated = new Set(prior);
    if (updated.has(path)) updated.delete(path); else updated.add(path);
    return updated;
  });
  const search = query.toLocaleLowerCase(locale());
  const entries = result?.roms ?? [];
  const filtered = search ? entries.filter((entry) => [entry.name, relativePath(entry.path, folder)].some((value) =>
    value.toLocaleLowerCase(locale()).includes(search))) : entries;
  const pageCount = Math.max(1, Math.ceil(filtered.length / perPage));
  const visible = filtered.slice(page * perPage, (page + 1) * perPage);
  const changePage = (delta: -1 | 1) => {
    const next = page + delta;
    return next < 0 || next >= pageCount ? "edge" as const : setPage(next);
  };
  useInput((action) => {
    if (working) return false;
    if (action === "lt" || action === "rt") return changePage(action === "lt" ? -1 : 1);
    return false;
  }, Layer.modal + 1, screen === "review" && !browse && !prompt);

  function argumentRows(): PanelRow[] {
    if (draft?.preset !== "custom") return [];
    const args = draft.arguments;
    const editArgument = (index: number) => enterText("Launch argument", args[index] ?? "", (value) => {
      const next = args.slice();
      if (encoded.encode(value).length > 1024 || /\p{Cc}/u.test(value)) { setIssue(t("Shorten the launch arguments.")); return; }
      if (value) next[index] = value; else next.splice(index, 1);
      updateDraft({ arguments: next });
    }, t("Use {rom}, {romDir} or {romName}. An empty field removes this argument."));
    return [
      ...args.map((arg, index) => ({ id: "argument-" + index, label: t("Argument {n}", { n: index + 1 }), value: arg, run: () => editArgument(index) })),
      { id: "add-argument", label: t("Add launch argument"), disabled: args.length >= 24, run: () => editArgument(args.length) },
    ];
  }

  const openBiosGuide = selectedPreset?.guide ?? selectedPreset?.download;
  const biosMissing = !!bios?.required && (!bios.requirements.length ||
    bios.requirements.some(({ found, need }) => need === "required" && !found));
  const description = selectedPreset?.system ? t(selectedPreset.system) : "";
  const versions = maintenance && [maintenance.installedVersion, maintenance.latestVersion !== maintenance.installedVersion ? maintenance.latestVersion : null]
    .filter(Boolean).join(" → ");
  const maintenanceRows: PanelRow[] = isTauri && selectedPreset && selectedPreset.id !== "custom" ? [
    { id: "check-update", label: t("Check for emulator updates"),
      detail: maintenance?.method === "melondsds" ? `melonDS DS · ${versions}` : versions || undefined,
      value: maintenance?.method === "melondsds" && maintenance.status === "updated" ? t("Up to date")
        : maintenance ? t(emulatorMaintenanceLabels[maintenance.status]) : undefined, run: () => void checkUpdates() },
    ...(maintenance?.method === "melondsds" && maintenance.status === "updateAvailable" && selectedExecutable
      ? [{ id: "update", label: `${t("Update")} melonDS DS`, run: () => setConfirmCore(selectedExecutable) }] : []),
    ...(maintenance?.method === "winget" && maintenance.status === "updateAvailable"
      ? [{ id: "update", label: t("Update emulator"), run: () => void checkUpdates(true) }] : []),
    ...(maintenance?.method === "official" && maintenance.officialUrl && ["manualUpdate", "updateAvailable", "versionUnknown"].includes(maintenance.status)
      ? [{ id: "official-update", label: t("Official update page"), run: () => official(maintenance.officialUrl) }] : []),
  ] : [];

  let title = t("Emulators and ROMs");
  let rows: PanelRow[] = [];
  let initial: string | undefined;
  const chooseConsole = (origin: typeof presetsOrigin.current) => {
    presetsOrigin.current = origin;
    presetFocus.current = undefined;
    if (origin === "discover") discoverFocus.current = "manual";
    open("presets");
  };
  const anotherConsole = () => {
    if (discovery && !onboardingFolder) return open("discover");
    setOnboardingFolder(undefined);
    open("profiles");
  };
  if (screen === "profiles" && onboarding) {
    title = t("Bring your console games to Aster");
    rows = [
      { id: "root", label: t("Choose a ROM folder"), disabled: !isTauri, run: () => setBrowse("emulationRoot") },
      { id: "detect", label: t("Find emulators and ROM folders"), disabled: !isTauri, run: () => void detect() },
      { id: "new", label: t("Choose a console"), run: () => { setOnboardingFolder(undefined); chooseConsole("profiles"); } },
      ...[...profiles].sort(byEmulatorLabel).map((entry) => ({
        id: entry.id, label: t("Import games with {name}", { name: emulatorProfileLabel(entry) }),
        run: () => { setId(entry.id); if (entry.folder) void scan(entry.folder, entry); else open("profile"); },
      })),
      { id: "finish", label: t("Set up later"), run: onContinue },
    ];
    initial = "root";
  } else if (screen === "profiles") {
    rows = [
      { id: "new", label: t("Set up an emulator"), run: () => chooseConsole("profiles") },
      { id: "detect", label: t("Detect installed emulators"), disabled: !isTauri, run: () => void detect() },
      ...(isTauri ? [{ id: "root", label: t("Choose an emulation folder"), detail: emulationRoot,
        run: () => setBrowse("emulationRoot") }] : []),
      ...[...profiles].sort(byEmulatorLabel).map((entry) => ({ id: entry.id, label: emulatorProfileLabel(entry),
        detail: entry.preset === "retroarch" ? undefined : emulatorPresets.find((preset) => preset.id === entry.preset)?.name,
        run: () => { setId(entry.id); setMaintenance(undefined); open("profile"); } })),
    ];
    initial = id || "new";
  } else if (screen === "discover") {
    title = t(onboarding ? "Choose a console" : "Detect installed emulators");
    initial = discoverFocus.current ?? (emulationScope ? "root:" + pathKey(emulationScope) : undefined);
    rows = [
      ...(detectedPlatforms.length ? [{ id: "guided", label: t("Set up detected consoles"), run: () => {
        discoverFocus.current = "guided";
        setGuided(true);
      } }] : []),
      ...offeredRoots.map((root) => {
        const key = pathKey(root);
        const active = Boolean(emulationScope && key === pathKey(emulationScope));
        const saved = savedRoots.some((path) => pathKey(path) === key);
        return { id: "root:" + key, label: root.split(/[\\/]+/).filter(Boolean).at(-1) ?? root,
          leading: <AsterIcon name="folder" />, detail: root,
          value: t(active ? "Active emulation folder" : saved ? "Saved emulation folder" : "Detected emulation folder"),
          pressed: active, run: () => void detect(root) };
      }),
      { id: "browse-root", label: t("Add a folder"), leading: <AsterIcon name="folder" />, disabled: !isTauri,
        run: () => setBrowse("emulationRoot") },
      ...detected.flatMap((emulator) => {
        const preset = emulatorPresets.find((entry) => entry.id === emulator.preset);
        return preset ? [{ id: emulator.executable, label: onboarding ? t(preset.system) : preset.name,
          detail: onboarding ? preset.name : emulator.executable, value: onboarding ? t("Emulator found") : undefined,
          run: () => useDetected(emulator) }] : [];
      }),
      ...Object.entries(discovery?.romFoldersByPreset ?? {}).flatMap(([id, folders]) => {
        const preset = emulatorPresets.find((entry) => entry.id === id);
        const matches = inEmulationRoot(folders);
        if (!preset || !matches.length || detected.some((entry) => entry.preset === id)) return [];
        const rowId = "rom-source-" + id;
        return [{ id: rowId, label: onboarding ? t(preset.system) : t("Configure {name}", { name: preset.name }), detail: onboarding ? preset.name : t(preset.system),
          value: t("ROM folder found"), run: () => {
            discoverFocus.current = rowId;
            edit({ ...createEmulatorProfile(preset), folder: matches.length === 1 ? matches[0] : undefined }, "discover", matches);
          } }];
      }),
      { id: "manual", label: t(onboarding ? "Choose a different console" : "Set up an emulator"), run: () => chooseConsole("discover") },
    ];
  } else if (screen === "presets") {
    title = t(onboarding ? "Choose a console" : "Choose an emulator");
    if (!onboarding) initial = presetFocus.current;
    rows = emulatorPresets.map((preset) => ({ id: preset.id,
      label: onboarding && preset.system ? t(preset.system) : preset.name || t("Custom emulator"),
      detail: onboarding ? preset.name : preset.system ? t(preset.system) : undefined,
      leading: onboarding ? undefined : <EmulatorMark preset={preset.id} />,
      run: () => {
        presetFocus.current = preset.id;
        edit({ ...createEmulatorProfile(preset), folder: onboarding ? onboardingFolder : undefined }, "presets");
      } }));
  } else if (screen === "edit" && draft) {
    title = onboarding ? t(step === 0 ? "Prepare {name}" : step === 1 ? "BIOS and firmware" : "ROM folder", { name: label(draft) }) : label(draft);
    const fields: PanelRow[] = [
      { id: "name", label: t("Profile name"), value: draft.name || t("Choose"), run: () => enterText("Profile name", draft.name, (value) => updateDraft({ name: value.slice(0, 96) })) },
      ...(draft.kind === "files" ? [{
        id: "extensions", label: t("ROM formats"), value: draft.extensions.join(", ") || undefined,
        run: () => enterText("ROM formats", draft.extensions.join(", "), (value) => {
          const extensions = parseRomExtensions(value);
          if (extensions) updateDraft({ extensions });
          else setIssue(t("Enter extensions separated by commas."));
        }, t("Enter extensions separated by commas.")),
      }] : []),
      ...argumentRows(),
    ];
    if (step === 0 || flatEdit) {
      const executableSelected = emuPath(draft.executable, "exe");
      const canContinue = executableSelected && draft.name.trim() && (draft.kind !== "files" || draft.extensions.length > 0)
        && (draft.preset !== "retroarch" || Boolean(retroArchCorePath(draft.arguments)));
      rows = [
        ...(canContinue && !flatEdit ? [{ id: "next", label: t("Continue"), run: () => skipTo(1) }] : []),
        ...(onboarding && !executableSelected && selectedPreset && isTauri && canInstallPortableEmulator(selectedPreset.id) ? [{ id: "install",
          label: t(installing ? "Installing emulator…" : "Install {name}", { name: selectedPreset.name }), disabled: installing,
          run: () => void installPreset() }] : []),
        { id: "executable", label: t(executableSelected ? "Emulator executable" : "Choose emulator executable"),
          detail: draft.executable || undefined, run: () => setBrowse("executable") },
        ...(isTauri && selectedPreset && selectedPreset.id !== "custom"
          ? [{ id: "rescan", label: t("Detect installed emulators"), run: () => void rescanExecutable() }] : []),
        ...candidates.map((emulator) => ({ id: emulator.executable, label: t("Use this executable"), detail: emulator.executable, run: () => {
          setCandidates([]); setSuggestions(emulator.romFolders);
          updateDraft(withDetectedExecutable(draft, emulator));
        } })),
        ...(!onboarding && !executableSelected && selectedPreset && isTauri && canInstallEmulator(selectedPreset.id) ? [{ id: "install",
          label: t(installing ? "Installing emulator…" : "Install {name}", { name: selectedPreset.name }), disabled: installing,
          run: () => void installPreset() }] : []),
        ...(!executableSelected && selectedPreset?.download ? [{ id: "download", label: t("Official download"), run: () => official(selectedPreset.download!) }] : []),
        ...(draft.preset === "retroarch" ? [{ id: "core", label: t("RetroArch core"), detail: retroArchCorePath(draft.arguments), run: () => setBrowse("core") }] : []),
        ...(draft.preset === "custom" || advanced ? fields : onboarding ? [] : [{ id: "advanced", label: t("Advanced options"), run: () => setAdvanced(true) }]),
      ];
      if (flatEdit && !advanced) {
        const biosRows: PanelRow[] = [
          ...(bios?.canImport && bios.requirements.some(({ found }) => !found) ? [
            { id: "bios-import", label: t("Choose a BIOS or firmware file"), run: () => setBrowse("biosFile") },
            { id: "bios-folder", label: t("Choose the folder containing the files"), run: () => setBrowse("biosSource") },
          ] : []),
          ...(bios && !bios.canImport && (bios.firmwareViaEmulator || (bios.required && !bios.appliesDirectory)) ? [{ id: "native-config", label: t("Open emulator settings"), run: setupEmulator }] : []),
          ...(isTauri && bios && (biosMissing || bios.required || bios.firmwareViaEmulator) ? [{ id: "check-bios", label: t("Check BIOS and firmware again"), run: () => { setIssue(""); setBiosAttempt((value) => value + 1); } }] : []),
          ...(biosMissing && openBiosGuide ? [{ id: "guide", label: t("Official setup guide"), run: () => official(openBiosGuide) }] : []),
        ];
        if (biosRows.length) biosRows[0] = { ...biosRows[0], sectionTitle: t("BIOS and firmware") };
        rows = [...rows, ...biosRows];
      }
    } else if (step === 1) {
      rows = [
        ...(bios?.canImport && bios.requirements.some(({ found }) => !found) ? [
          { id: "bios-import", label: t("Choose a BIOS or firmware file"), run: () => setBrowse("biosFile") },
          { id: "bios-folder", label: t("Choose the folder containing the files"), run: () => setBrowse("biosSource") },
        ] : []),
        ...(bios && !bios.canImport && (bios.firmwareViaEmulator || (bios.required && !bios.appliesDirectory)) ? [{ id: "native-config", label: t("Open emulator settings"), run: setupEmulator }] : []),
        ...(isTauri && bios && (biosMissing || bios.required || bios.firmwareViaEmulator) ? [{ id: "check-bios", label: t("Check BIOS and firmware again"), run: () => { setIssue(""); setBiosAttempt((value) => value + 1); } }] : []),
        ...(biosMissing && openBiosGuide ? [{ id: "guide", label: t("Official setup guide"), run: () => official(openBiosGuide) }] : []),
        { id: "next", label: t(biosMissing ? "Configure BIOS later" : "Continue"), disabled: biosChecking, run: () => skipTo(2) },
      ];
      initial = biosMissing && bios?.canImport ? "bios-import" : "next";
    } else {
      rows = [
        ...(draft.folder && isTauri ? [{ id: "save-import", label: t("Save and review ROMs"), detail: draft.folder, run: () => void save(true) }] : []),
        { id: "rom-folder", label: t("Choose a ROM folder"), detail: draft.folder, disabled: !isTauri, run: () => setBrowse("draftRoms") },
        ...suggestions.filter((path) => path !== draft.folder).map((path) => ({ id: "folder:" + path, label: t("Suggested ROM folder"), detail: path,
          run: () => updateDraft({ folder: path }) })),
        { id: "save", label: t(draft.folder ? "Save profile" : "Save profile without importing"), run: () => void save() },
      ];
    }
  } else if (screen === "profile" && profile && onboarding) {
    title = t("Import games with {name}", { name: emulatorProfileLabel(profile) });
    rows = [
      { id: "import", label: t(profile.folder ? "Review ROMs" : "Choose a ROM folder"), detail: profile.folder,
        run: () => { if (profile.folder) void scan(profile.folder); else setBrowse("roms"); }, disabled: !isTauri },
      { id: "another", label: t("Set up another console"), run: anotherConsole },
      { id: "finish", label: t("Continue setup"), run: onContinue },
    ];
  } else if (screen === "profile" && profile) {
    title = emulatorProfileLabel(profile);
    if (typeof entry === "object" && entry.focusGraphics && onGraphics) initial = "graphics";
    // Andrea, 10 Dec (E64): «va tutto ridisegnato in questi menu». Every row with its icon, no path under
    // any of them: the folder, the executable and the versions are on the right, for the row in focus.
    const icon = (name: string) => <AsterIcon name={name} />;
    rows = [
      // Andrea, 10 Dec (E81): no «Import ROMs» and no «Choose a ROM folder» on an emulator: the library reads the ROM folders by itself.

      ...(onGraphics ? [{ id: "graphics", label: t("Emulation graphics and audio"),
        leading: icon("graphicsCard"), run: () => onGraphics(profile.id) }] : []),
      // Andrea, 10 Dec (E70): opened from the emulator's dialog, which already has «Open emulator».
      ...(isTauri && typeof entry !== "object" ? [{ id: "open-emulator", label: t("Open emulator"), leading: icon("play"), run: setupEmulator }] : []),
      ...maintenanceRows.map((row) => ({ ...row, detail: undefined, leading: icon(row.id === "check-update" ? "libraryRefresh" : "download") })),
      // Andrea, 10 Dec (E82): no «Edit profile» and no «Remove profile» on any emulator.

    ];
  } else if (screen === "remove" && profile) {
    title = t("Remove profile");
    rows = [
      { id: "keep", label: t("Keep profile"), run: back },
      { id: "remove", label: t("Remove {name}", { name: emulatorProfileLabel(profile) }), run: () => void remove() },
    ];
  } else if (screen === "review") {
    title = t("Review ROMs");
    const missing = new Set(result?.missingParts);
    const importable = filtered.filter((entry) => !missing.has(entry.path));
    const allSelected = importable.length > 0 && importable.every((entry) => chosen.has(entry.path));
    rows = [
      { id: "confirm", label: t("Add selected games"), value: String(chosen.size), run: () => void importRoms(), disabled: !chosen.size || !result },
      { id: "choose", label: t("Choose a ROM folder"), run: () => setBrowse("roms") },
      ...(entries.length ? [
        { id: "filter", label: t("Find ROMs"), value: query || undefined, run: () => enterText("Find ROMs", query, (value) => { if (value !== query) { setQuery(value); setPage(0); } }) },
        { id: "all", label: t(allSelected ? "Clear selection" : "Select all results"), disabled: !importable.length,
          run: () => setChosen((prior) => {
            const updated = new Set(prior);
            for (const entry of importable) {
              if (allSelected) updated.delete(entry.path); else updated.add(entry.path);
            }
            return updated;
          }) },
      ] : []),
      ...(pageCount > 1 ? [
        { id: "previous", label: t("Previous page"), value: String(page + 1) + " / " + pageCount, run: () => changePage(-1), disabled: page === 0 },
        { id: "next", label: t("Next page"), value: String(page + 1) + " / " + pageCount, run: () => changePage(1), disabled: page + 1 === pageCount },
      ] : []),
      ...visible.map((entry) => ({ id: "rom:" + entry.path, label: entry.name, detail: relativePath(entry.path, folder),
        value: missing.has(entry.path) ? t("Disc files missing") : chosen.has(entry.path) ? t("Marked for import") : <PanelRowAction label={t("Select")} />,
        disabled: missing.has(entry.path), run: () => toggle(entry.path) })),
    ];
  } else if (screen === "complete") {
    title = t(importedCount == null ? "Emulator profile saved" : importedCount ? "Games added to your library" : "Library updated");
    rows = [
      { id: "finish", label: t("Continue setup"), run: onContinue },
      { id: "another", label: t("Set up another console"), run: anotherConsole },
    ];
  }
  if (working && working !== "scan" && working !== "discover") rows = rows.map((row) => ({ ...row, disabled: true }));
  if (onboarding && installing) rows = rows.map((row) => ({ ...row, disabled: true }));
  if (working === "scan" || working === "discover") rows = [];

  const view = screen === "edit" ? `${screen}:${step}` : screen;
  const pageContent = useScreenEntry<HTMLDivElement>(browse || (prompt && screen !== "review") ? null : screen === "review" ? `review:${page}` : "content");
  const pickerMode = browse === "executable" ? "executable" : browse === "biosFile" || browse === "core" ? "file" : "folder";
  const setupScene = screen === "edit" ? step === 0 ? "executable" : step === 1 ? "firmware" : "romFolder" :
    screen === "profile" || screen === "remove" ? "romFolder" : screen;
  const pickerTitle = browse === "executable" ? "Choose emulator executable" : browse === "biosFile" ? "Choose a BIOS or firmware file" :
    browse === "biosSource" ? "Choose the folder containing the files" : browse === "core" ? "RetroArch core" :
    browse === "emulationRoot" && !onboarding ? "Choose an emulation folder" : "Choose a ROM folder";
  const pickerPath = browse === "executable" ? folderOf(draft?.executable ?? "") : browse === "core" ?
    (core && emuPath(core, "dll") ? folderOf(core) : folderOf(draft?.executable ?? "")) : browse === "biosFile" ?
    bios?.sourceFolder : browse === "biosSource" ? bios?.sourceFolder :
    browse === "emulationRoot" ? preferredRoot : browse === "draftRoms" ? draft?.folder :
    (screen === "review" && folder) || profile?.folder;

  if (guided && discovery) {
    return <div className="emulator-profiles"><GuidedEmulationSetup platforms={detectedPlatforms} emulators={discovery.emulators}
      root={scannedRoot ?? emulationRoot} biosSourceFolder={emulationBiosSource(biosFolders, offeredRoots, emulationScope)}
      onClose={() => setGuided(false)} onFinish={onboarding ? onContinue : undefined} persist={persist} /></div>;
  }

  const headingProfile = screen === "edit" ? draft : screen === "profile" || screen === "review" ? profile : null;
  // E64: what used to sit under the rows, shown on the right for the row in focus; long paths slide.
  const profileDetail = (id: string) => {
    const text = id === "import" || id === "other-folder" ? profile?.folder
      : id === "open-emulator" ? profile?.executable
      : id === "check-update" ? versions || undefined
      : id === "edit" ? description || undefined : undefined;
    return text ? <ScrollingText text={text} /> : undefined;
  };

  // Andrea, 10 Dec (E79): «Add an emulator manually» from Settings is a pop-up like «Manage installed games».
  const card = !onboarding && entry === "custom";
  const heading = headingProfile ? <span className="emulator-profile-heading is-emulator">
    <EmulatorMark preset={headingProfile.preset ?? ""} />
    <span>{title}</span>
  </span> : undefined;
  const pageView = <div ref={pageContent} inert={!!browse || !!prompt} aria-hidden={browse || prompt ? true : undefined}>
      <AnimatePresence initial={onboarding && !reduced} mode="wait">
        <motion.div key={view} initial={false} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .22, ease: "easeOut" }}>
          <EmulatorScreen key={screen === "review" ? "page:" + page : view} title={title} rows={rows} initialId={initial}
            syncFocus={initial === "graphics" || screen === "discover" || (screen === "presets" && !onboarding)} themedScroll
            // Andrea, 10 Dec (E63): the emulator's own icon beside its name, not the console's logo.
            titleContent={heading} embedded={card} settingsRows={card} canonical={card}
            context={onboarding || card ? undefined : item => <SettingsContext item={{ id: emulatorHelpId(screen, item.id), label: item.label,
              description: undefined }}
              illustration={screen === "presets" ? <EmulatorMark preset={item.id} /> : undefined}
              choice={screen === "profile" ? profileDetail(item.id) : undefined} />}
            active={!browse && !prompt} onClose={back} backLabel={onboarding && screen === "complete" ? "Continue setup" : "Back"}>
            {onboarding && <SetupEmulatorIllustration scene={setupScene} detail={screen === "presets" ? onboardingFolder : screen === "profiles" ? undefined : (draft || profile)?.name} />}
            {/* Andrea, 10 Dec (E79): the steps are tabs you can reach: LB and RB, or a click. */}
            {screen === "edit" && !flatEdit && <div role="tablist" aria-label={t("Emulator setup steps")} className="emulator-steps">
              <HintGlyphButton button="lb" label={t("Previous")} onActivate={() => goToStep(step - 1)} />
              {steps.map((item, index) => <button key={item} type="button" role="tab" tabIndex={-1} aria-selected={step === index}
                aria-current={step === index ? "step" : undefined} disabled={index < firstEditStep.current}
                onMouseDown={(event) => event.preventDefault()} onClick={() => goToStep(index)}>{t(item)}</button>)}
              <HintGlyphButton button="rb" label={t("Next")} onActivate={() => goToStep(step + 1)} />
            </div>}
            {screen === "review" && <p className="emulator-path">{folder}</p>}
            {onboarding && installing && <p className="emulator-status" role="status">{t("Installing emulator…")}</p>}
            {working && <p className="emulator-status" role="status">{t(working === "scan" || working === "discover" ? "Scanning…" : working === "import" ? "Importing games…" :
              working === "maintenance" ? "Checking emulator…" : working === "bios-import" ? "Importing BIOS…" : "Saving…")}</p>}
            {biosScreen && biosChecking && !working && <p className="emulator-status" role="status">{t("Checking BIOS and firmware…")}</p>}
            {/* E64: on a ready profile the BIOS list shows only when a required file is missing. */}
            {biosScreen && bios && (screen === "edit" || biosMissing) && <EmulatorBiosRequirements status={bios} />}
            {screen === "discover" && !working && !issue && !detectedPlatforms.length &&
              <p className="emulator-status">{t(emulationScope ? "No console games recognized in this folder." : "Choose a folder with your console games.")}</p>}
            {screen === "discover" && !working && discovery?.romScanTruncated && <p className="emulator-status">{t("Choose a smaller folder to review all matches.")}</p>}
            {screen === "review" && result?.truncated && <p className="emulator-status">{t("Choose a smaller folder to review all matches.")}</p>}
            {screen === "review" && result && !filtered.length && <p className="emulator-status">{t("No matching ROMs")}</p>}
            {screen === "profile" && !isTauri && <p className="emulator-status">{t("Import ROMs in Aster for Windows.")}</p>}
            {issue && <p className="emulator-status is-error" role="alert">{issue}</p>}
          </EmulatorScreen>
        </motion.div>
      </AnimatePresence>
    </div>;
  const pickers = <>
    {confirmCore && confirmCore === selectedExecutable && maintenance && <CoreUpdateConfirmation update={maintenance}
      close={() => setConfirmCore(undefined)} confirm={() => { setConfirmCore(undefined); void checkUpdates(true); }} />}
    {browse && <FolderPicker cancelDirect={!!entry} mode={pickerMode} title={t(pickerTitle)} initial={pickerPath || null}
      onDone={(path) => {
        setBrowse(null);
        if (!path) { if (entry === "folder" && browse === "emulationRoot" && !discovery) onClose(); return; }
        if (browse === "executable") {
          setSuggestions([]);
          setCandidates([]);
          updateDraft({ executable: path });
        } else if (browse === "core") {
          if (!emuPath(path, "dll")) return setIssue(t("Choose a RetroArch core."));
          updateDraft({ arguments: withRetroArchCore(draft?.arguments ?? ["{rom}"], path) });
        } else if (browse === "biosSource" || browse === "biosFile") void importBios(path);
        else if (browse === "emulationRoot") void detect(path);
        else if (browse === "draftRoms") updateDraft({ folder: path });
        else void scan(path);
      }} />}
    {prompt && <TextPrompt title={prompt.title} initial={prompt.initial} hint={prompt.hint} presentation={onboarding ? "onboarding" : undefined} onDone={(value) => {
      setPrompt(null);
      if (value !== null) prompt.select(value);
    }} />}
  </>;
  if (card) return <>
    <PopupCard label={title} heading={heading ?? title} active={!browse && !prompt} onClose={back} className="emulator-profiles-popup">
      {pageView}
    </PopupCard>
    {pickers}
  </>;
  return <div className={`emulator-profiles${onboarding ? " is-onboarding" : ""}`}>
    {pageView}
    {pickers}
  </div>;
}
