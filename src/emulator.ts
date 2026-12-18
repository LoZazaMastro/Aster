import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import { activityProgress, downloadRate, trackActivityTransfer, useActivityTransfers, type DownloadSample } from "./activityTransfers";
import { patchAster } from "./aster";
import { errorText, t } from "./i18n";
import { openAsterSettings } from "./settingsRoute";
import { gameDownloadNotice, useStore } from "./store";
import type { EmulationAudioLayout, EmulationGraphicsPreferences, Game, Settings } from "./types";

export type EmulatorProfile = {
  id: string;
  name: string;
  executable: string;
  extensions: string[];
  arguments: string[];
  kind: "files" | "rpcs3";
  preset?: string;
};

type EmulatorPreset = {
  id: string;
  name: string;
  system: string;
  extensions: string[];
  arguments: string[];
  download?: string;
  guide?: string;
  kind: EmulatorProfile["kind"];
};

export type SavedEmulatorProfile = EmulatorProfile & {
  autoSystemFiles?: boolean;
  preset: string; folder?: string; biosFolder?: string; platform?: string; discoveredFolder?: string;
  graphicsOverride?: EmulationGraphicsPreferences;
  pspRenderScale?: number;
  pspTexture?: { filter?: number; anisotropy?: number };
  dolphinAnisotropy?: number;
  pcsx2TextureFilter?: number;
  duckstationTextureFilter?: "Nearest" | "BilinearBinAlpha";
  audioLayoutOverride?: EmulationAudioLayout | null;
};
export async function persistEmulatorProfiles(update: (profiles: SavedEmulatorProfile[]) => SavedEmulatorProfile[]) {
  const previous = useStore.getState().settings?.aster?.emulatorProfiles;
  const saved = update(previous ?? []);
  try { await patchAster({ emulatorProfiles: saved }); }
  catch (error) {
    const state = useStore.getState();
    if (state.settings?.aster?.emulatorProfiles === saved) {
      useStore.setState({ settings: { ...state.settings, aster: { ...state.settings.aster, emulatorProfiles: previous } } });
    }
    throw error;
  }
}
export type RomEntry = { path: string; name: string };
export type EmulatorScan = { roms: RomEntry[]; truncated: boolean; missingParts?: string[] };
export type DiscoveredEmulator = { preset: string; executable: string; romFolders: string[]; cores?: Record<string, string>; vitaApps?: string };
export type DiscoveredRomPlatform = { platform: string; preset: string; folder: string; count: number; extensions: string[]; paths: string[]; retroarchExtensions?: string[]; retroarchCore?: string };
type EmulatorDiscovery = {
  emulators: DiscoveredEmulator[];
  rpcs3Folders: string[];
  biosFolders?: string[];
  emulationRoots?: string[];
  romFoldersByPreset?: Record<string, string[]>;
  romPlatforms?: DiscoveredRomPlatform[];
  romScanTruncated?: boolean;
};

declare module "./types" {
  interface AsterSettings {
    emulatorProfiles?: SavedEmulatorProfile[];
    emulationRoot?: string;
  }
}

export const emulatorPresets: EmulatorPreset[] = [
  { id: "retroarch", name: "RetroArch", system: "Multiple systems", extensions: [], arguments: ["-L", "", "{rom}"], kind: "files",
    download: "https://www.retroarch.com/?page=platforms", guide: "https://docs.libretro.com/guides/download-cores/" },
  { id: "dolphin", name: "Dolphin", system: "GameCube · Wii", extensions: ["iso", "gcm", "gcz", "rvz", "wbfs", "wia", "ciso", "dol", "elf"],
    arguments: ["--batch", "--exec", "{rom}"], kind: "files", download: "https://dolphin-emu.org/download/" },
  { id: "cemu", name: "Cemu", system: "Wii U", extensions: ["wua", "rpx"],
    arguments: ["-g", "{rom}"], kind: "files", download: "https://cemu.info/" },
  { id: "azahar", name: "Azahar", system: "Nintendo 3DS", extensions: ["cci", "3ds", "cxi", "3dsx", "zcci", "zcxi", "z3dsx"],
    arguments: ["{rom}"], kind: "files", download: "https://azahar-emu.org/" },
  { id: "eden", name: "Eden", system: "Nintendo Switch", extensions: ["xci", "xcz", "nsp", "nsz", "nro"],
    arguments: ["-f", "-g", "{rom}"], kind: "files", download: "https://eden-emu.dev/downloads/" },
  { id: "vita3k", name: "Vita3K", system: "PlayStation Vita", extensions: ["vpk", "bin"],
    arguments: ["--frontend", "sdl", "-F", "--keep-config", "-r", "{rom}"], kind: "files", download: "https://vita3k.org/download.html" },
  { id: "mednafen", name: "Mednafen", system: "Saturn", extensions: ["cue", "chd", "ccd", "iso", "bin", "m3u", "m3u8"],
    arguments: ["-video.fs", "1", "{rom}"], kind: "files", download: "https://mednafen.github.io/releases/" },
  { id: "pcsx2", name: "PCSX2", system: "PlayStation 2", extensions: ["iso", "chd", "cso", "bin", "cue", "img", "mdf", "nrg", "gz"],
    arguments: ["-fullscreen", "-batch", "--", "{rom}"], kind: "files", download: "https://pcsx2.net/downloads/" },
  { id: "rpcs3", name: "RPCS3", system: "PlayStation 3", extensions: ["bin", "iso"],
    arguments: ["{rom}"], kind: "rpcs3", download: "https://rpcs3.net/download", guide: "https://rpcs3.net/quickstart" },
  { id: "ppsspp", name: "PPSSPP", system: "PlayStation Portable", extensions: ["iso", "cso", "chd", "pbp"],
    arguments: ["--fullscreen", "{rom}"], kind: "files", download: "https://www.ppsspp.org/download/" },
  { id: "mgba", name: "mGBA", system: "Game Boy · Game Boy Color · Game Boy Advance", extensions: ["gb", "gbc", "gba"],
    arguments: ["{rom}"], kind: "files", download: "https://mgba.io/downloads.html" },
  { id: "mesen", name: "Mesen", system: "NES · SNES", extensions: ["nes", "fds", "sfc", "smc"],
    arguments: ["{rom}"], kind: "files", download: "https://www.mesen.ca/" },
  { id: "snes9x", name: "Snes9x", system: "Super Nintendo", extensions: ["sfc", "smc", "fig", "swc", "jma", "zip"],
    arguments: ["{rom}"], kind: "files", download: "https://github.com/snes9xgit/snes9x/releases" },
  { id: "mupen64plus", name: "Mupen64Plus", system: "Nintendo 64", extensions: ["z64", "n64", "v64"],
    arguments: ["--fullscreen", "{rom}"], kind: "files", download: "https://github.com/mupen64plus/mupen64plus-core/releases" },
  { id: "melonds", name: "melonDS", system: "Nintendo DS", extensions: ["nds"],
    arguments: ["--fullscreen", "{rom}"], kind: "files", download: "https://github.com/melonDS-emu/melonDS/releases" },
  { id: "duckstation", name: "DuckStation", system: "PlayStation", extensions: ["m3u", "m3u8", "cue", "chd", "pbp", "iso", "img", "bin", "ccd", "mds"],
    arguments: ["-batch", "-fullscreen", "--", "{rom}"], kind: "files", download: "https://github.com/stenzek/duckstation/releases" },
  { id: "flycast", name: "Flycast", system: "Dreamcast", extensions: ["chd", "gdi", "cdi", "cue"],
    arguments: ["{rom}"], kind: "files", download: "https://github.com/flyinghead/flycast/releases" },
  { id: "xemu", name: "xemu", system: "XBOX", extensions: ["iso"],
    arguments: ["-full-screen", "-dvd_path", "{rom}"], kind: "files", download: "https://xemu.app/docs/", guide: "https://xemu.app/docs/required-files/" },
  { id: "xenia", name: "Xenia", system: "XBOX 360", extensions: ["iso", "xex"],
    arguments: ["{rom}"], kind: "files", download: "https://xenia.jp/download/" },
  { id: "mame", name: "MAME", system: "Arcade", extensions: ["zip", "7z"],
    arguments: ["{romName}", "-rompath", "{romDir};roms"], kind: "files", download: "https://www.mamedev.org/release.html",
    guide: "https://docs.mamedev.org/" },
  { id: "custom", name: "", system: "", extensions: [], arguments: ["{rom}"], kind: "files" },
];

function nativeProfile({ id, name, executable, extensions, arguments: args, kind, preset }: EmulatorProfile): EmulatorProfile {
  const nativePreset = preset === "eden" || preset === "vita3k" || (preset === "retroarch" && extensions.some(ext => /^\.?gba$/i.test(ext.trim())))
    ? preset : undefined;
  return { id, name, executable, extensions, arguments: args, kind, preset: nativePreset };
}

const portablePresets = new Set(["flycast", "xemu", "ppsspp", "xenia", "pcsx2", "rpcs3", "retroarch",
  "dolphin", "cemu", "azahar", "eden", "vita3k", "duckstation", "mednafen", "mame"]);
export const canInstallPortableEmulator = (preset: string | undefined) => !!preset && portablePresets.has(preset);
export const canInstallEmulator = (preset: string | undefined) => canInstallPortableEmulator(preset) || !!preset &&
  ["mgba", "mesen", "melonds"].includes(preset);
export const usePortableEmulatorDownload = () => useActivityTransfers(state => Object.keys(state.jobs).some(id => id.startsWith("emulator:")));

type EmulatorInstallProgress = { preset: string; phase: "download" | "extract"; received: number; total: number };

export async function installEmulator(preset: string, portableOnly = false) {
  if (!canInstallPortableEmulator(preset)) return invoke("emulator_install", { preset, portableOnly });
  const id = `emulator:${preset}`;
  if (useActivityTransfers.getState().jobs[id]) throw new Error(t("An emulator installation is already in progress"));
  const name = emulatorPresets.find(item => item.id === preset)?.name ?? preset;
  const transfer = trackActivityTransfer({ id, kind: "batch", state: "queued", title: t("Install {name}", { name }),
    icon: "emulator", open: () => {
      if (useStore.getState().view !== "settings") openAsterSettings("emulation");
    } });
  let remove: (() => void) | undefined;
  try {
    remove = await listen<EmulatorInstallProgress>("aster:emulator-install-progress", ({ payload }) => {
      if (payload.preset !== preset) return;
      transfer.update({ state: payload.phase === "extract" ? "processing" : "running",
        progress: activityProgress(payload.received, payload.total, "bytes") });
    });
    return await invoke("emulator_install", { preset, portableOnly });
  } finally {
    remove?.();
    transfer.finish();
  }
}
export const discoverEmulators = (root?: string) => invoke<EmulatorDiscovery>("emulator_discover", { root });

export type EmulatorMaintenance = {
  preset: string;
  method: "winget" | "official";
  status: "notInstalled" | "updateAvailable" | "upToDate" | "versionUnknown" | "updated" | "restartRequired" | "manualUpdate";
  installedVersion?: string;
  latestVersion?: string;
  officialUrl: string;
};

export const checkEmulatorUpdate = (preset: string, executable?: string) =>
  invoke<EmulatorMaintenance>("emulator_check_update", { preset, executable });
export const updateEmulator = (preset: string, executable?: string) =>
  invoke<EmulatorMaintenance>("emulator_update", { preset, executable });

export type EmulatorBiosContext = { platform?: string; core?: string; sourceFolder?: string; arguments?: readonly string[] };
export type EmulatorBiosNeed = "none" | "optional" | "conditional" | "required";
export type EmulatorBiosRequirement = {
  label: string;
  found: boolean;
  filenames: string[];
  sizes: number[];
  need: Exclude<EmulatorBiosNeed, "none">;
  validation: "unresolved" | "missing" | "candidate" | "verified" | "installed";
  sourceAvailable: boolean;
};

export type EmulatorBiosStatus = {
  folder?: string | null;
  folderKind?: "chosen" | "configured" | "default" | null;
  sourceFolder?: string | null;
  required: boolean;
  need: EmulatorBiosNeed;
  requirements: EmulatorBiosRequirement[];
  canImport: boolean;
  firmwareViaEmulator: boolean;
  appliesDirectory: boolean;
  importState?: "alreadyPresent" | "copied" | "pendingEmulator" | null;
  sourceUse?: "copiedAndActive" | "originalInUse";
  configurationApplied?: boolean;
};

export const checkEmulatorBios = (preset: string, executable: string, folder?: string, context?: EmulatorBiosContext) =>
  invoke<EmulatorBiosStatus>("check_emulator_bios", { preset, executable, folder, context });
export const importEmulatorBios = (preset: string, executable: string, folder: string | undefined, file: string, context?: EmulatorBiosContext) =>
  invoke<EmulatorBiosStatus>("import_emulator_bios", { preset, executable, folder, file, context });
/** Request 128: the one folder where the player drops BIOS, keys and firmware, in any form. */
export type BiosFolderEmulator = {
  profileId: string;
  preset: string;
  name: string;
  copied: boolean;
  pendingEmulator: boolean;
  found: string[];
  missing: string[];
  requiredMissing: boolean;
  downloadFile?: string | null;
  downloadState?: "downloading" | "failed" | "waiting" | null;
};
export type BiosFolderReport = { folder: string; emulators: BiosFolderEmulator[] };
export const biosFolderLocation = () => invoke<string>("bios_folder_location");
export const biosFolderSweep = (profileIds: string[]) => invoke<BiosFolderReport>("bios_folder_sweep", { profileIds });
export const openBiosFolder = () => invoke<void>("bios_folder_open");
export const onBiosFolder = (callback: (report: BiosFolderReport) => void) =>
  listen<BiosFolderReport>("aster:bios-folder", (event) => callback(event.payload));
export const openEmulatorSetup = (executable: string, launchArguments?: readonly string[]) =>
  invoke<void>("open_emulator_setup", { executable, arguments: launchArguments });
export const openEmulatorFolder = (executable: string) => invoke<void>("open_emulator_folder", { executable });

export type SavedEmulatedGame = { title: string; romPath: string; profileId: string | null; discs?: { number: number; path: string }[] };
export type EmulatedGameGraphics = {
  preference: EmulationGraphicsPreferences | null;
  inherited: EmulationGraphicsPreferences | null;
  available: boolean;
  options?: readonly ("widescreen" | "crt")[];
  audioOptions?: readonly EmulationAudioLayout[];
};

export const emulatedGameSettings = (id: string) => invoke<SavedEmulatedGame>("emulated_game_settings", { id });
export const saveEmulatedGameSettings = (id: string, { title, romPath, profileId }: SavedEmulatedGame) =>
  invoke<Game[]>("save_emulated_game_settings", { id, title, romPath, profileId });
export const emulatedGameGraphics = (id: string) => invoke<EmulatedGameGraphics>("emulated_game_graphics", { id });
export const emulatorProfileGraphics = (id: string) => invoke<EmulatedGameGraphics>("emulator_profile_graphics", { id });
export const saveEmulatedGameGraphics = (id: string, preference: EmulationGraphicsPreferences | null) =>
  invoke<void>("save_emulated_game_graphics", { id, preference });

export type TexturePack = {
  state: "unsupported" | "unidentified" | "none" | "available" | "installed" | "own";
  serial?: string;
  size?: number;
  /** Told for an installed pack: whether the emulator is set to load it. */
  active?: boolean;
  /** The installed pack's name, where Aster installed it. */
  name?: string;
  /** How many packs the list keeps for this game. */
  choices?: number;
};
/** One of the packs the list keeps for a game; `id` installs this one. */
export type TextureChoice = { id: string; name: string; size: number; installed: boolean };
export const emulationTextureChoices = (id: string) => inApp() ? invoke<TextureChoice[]>("emulation_texture_choices", { id })
  : Promise.resolve<TextureChoice[]>([
    { id: "sample-hd", name: "Spider-Man 2 HD Textures", size: 1_610_612_736, installed: true },
    { id: "sample-remaster", name: "Spider-Man 2 Remastered", size: 2_254_857_830, installed: false },
  ]);
export const openTextureFolder = (id: string) => invoke<void>("emulation_texture_open", { id });
/** `name` is the game's; `packName` the installed pack's. */
export type LibraryTexturePack = TexturePack & { id: string; name: string; packName?: string };
/** `speed` is in bytes per second, while the pack downloads. */
type TextureProgress = { id: string; phase: "download" | "verify" | "extract"; received: number; total: number; speed?: number };
/** What the RS menu and the texture screens say the job is doing. */
export const texturePhaseText = (phase: TextureProgress["phase"]) => phase === "download" ? t("Downloading the Texture Pack")
  : phase === "verify" ? t("Checking the downloaded file") : t("Putting the textures in place");

export const emulationTexturePack = (id: string) => inApp() ? invoke<TexturePack>("emulation_texture_pack", { id })
  : Promise.resolve<TexturePack>({ state: "installed", serial: "SLES-52373", size: 1_610_612_736, active: true, name: "Spider-Man 2 HD Textures", choices: 2 });
export const gameHasTexturePack = (pack?: TexturePack) =>
  pack?.state === "available" || pack?.state === "installed" || pack?.state === "own";

export type GameImprovement = {
  id: string;
  name: string;
  enabled: boolean;
  retroAchievements: "compatible" | "incompatible" | "unknown";
};
export type GameImprovements = {
  gecko: GameImprovement[];
  addGecko: boolean;
  patches: GameImprovement[];
  edenStatus?: "needsLaunch" | "catalogUnavailable";
};
export const gameImprovements = (id: string) => inApp()
  ? invoke<GameImprovements>("emulation_game_enhancements", { id })
  : Promise.resolve<GameImprovements>({ gecko: [], addGecko: false, patches: [] });
export const saveGameImprovement = (id: string, key: string, enabled: boolean) =>
  invoke<void>("emulation_game_enhancement_toggle", { id, key, enabled });
export const addGameGeckoCode = (id: string, name: string, code: string) =>
  invoke<void>("emulation_add_gecko", { id, name, code });
export const gameHasImprovements = (choices?: GameImprovements) =>
  !!choices && (choices.gecko.length > 0 || choices.patches.length > 0 || !!choices.edenStatus);
/** Sample packs for the browser preview (npm run dev), so the texture screens can be seen without the app. */
const SAMPLE_TEXTURE_LIBRARY: LibraryTexturePack[] = [
  { id: "sample-spiderman-2", name: "Spider-Man 2", state: "installed", serial: "SLES-52373", size: 1_610_612_736, active: true, packName: "Spider-Man 2 HD Textures", choices: 2 },
  { id: "sample-metroid-prime", name: "Metroid Prime", state: "available", serial: "GM8E01", size: 3_328_599_654, choices: 1 },
  { id: "sample-mgs", name: "Metal Gear Solid", state: "available", serial: "SLUS-00594", size: 734_003_200, choices: 1 },
  { id: "sample-crisis-core", name: "Crisis Core: Final Fantasy VII", state: "own", serial: "ULUS-10336" },
  // Enough rows to fill the card both ways, so the scrolling lists can be checked (Andrea, 11 Dec).
  ...Array.from({ length: 14 }, (_, index): LibraryTexturePack => ({ id: `sample-installed-${index}`, name: `Sample Game ${index + 1}`,
    state: "installed", serial: `SLUS-2${String(index).padStart(4, "0")}`, size: 900_000_000, active: true, packName: `Sample Game ${index + 1} HD`, choices: 1 })),
  ...Array.from({ length: 14 }, (_, index): LibraryTexturePack => ({ id: `sample-available-${index}`, name: `Sample Classic ${index + 1}`,
    state: "available", serial: `SLES-5${String(index).padStart(4, "0")}`, size: 1_200_000_000, choices: 1 })),
];
const inApp = () => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
export const emulationTextureLibrary = () => inApp() ? invoke<LibraryTexturePack[]>("emulation_texture_library")
  : Promise.resolve(SAMPLE_TEXTURE_LIBRARY);
export const removeTexturePack = (id: string) => invoke<TexturePack>("emulation_texture_remove", { id });
/** Request 137: the newest Widescreen Patches from PCSX2's authors, put in every PCSX2 folder the player has. */
export type WidescreenPatchesReport = { folders: number; updated: number; bytes: number };
export const downloadWidescreenPatches = () => inApp() ? invoke<WidescreenPatchesReport>("widescreen_patches_download")
  : new Promise<WidescreenPatchesReport>((resolve) => setTimeout(() => resolve({ folders: 1, updated: 1, bytes: 2_184_203 }), 1200));
/** Asked again for a pack already in place, Aster only turns the emulator's own switch on. */
export const loadTexturePack = (id: string) => invoke<TexturePack>("emulation_texture_install", { id });
/** Andrea, 14 Dec: «chiudo il programma e poi lo riapro, non ricomincia il download da dove l'avevo lasciato».
 *  Any end of the download, the closing of Aster included, took the pack off the list to go on with. Only a
 *  pack that arrived, or one the player stopped here, leaves it now. */
const stoppedTexturePacks = new Set<string>();
export const cancelTexturePack = (id: string) => {
  stoppedTexturePacks.add(id);
  settleTexturePack(id);
  return invoke<boolean>("emulation_texture_cancel", { id });
};
/** The pack being installed, for the screens that show it: one at a time. */
export const useTextureJob = create<{ job?: TextureProgress }>(() => ({}));

/** Older versions only saved individual installs. Keep their explicit variant, retry count and order. */
type PendingTexturePack = { id: string; name: string; pack?: string; failed?: number; batch?: boolean };
const PENDING_TEXTURES = "aster-texture-pending";
// The startup callback is delayed. Work the player just started is not a previous session.
const attemptedThisSession = new Set<string>();
let sessionQueue: PendingTexturePack[] | undefined;
let queueReadable = true;
function pendingTexturePacks(): PendingTexturePack[] {
  if (sessionQueue) return sessionQueue;
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(PENDING_TEXTURES) ?? "[]");
    if (!Array.isArray(saved)) return [];
    // Older queues can contain the same game more than once. Keep its position and
    // explicit selection, and never retry it twice on the same startup.
    const unique = new Map<string, PendingTexturePack>();
    for (const row of saved) {
      if (!row || typeof row.id !== "string" || typeof row.name !== "string"
        || (row.pack !== undefined && typeof row.pack !== "string")
        || (row.batch !== undefined && typeof row.batch !== "boolean")) continue;
      const previous = unique.get(row.id);
      if (previous && ((previous.pack && !row.pack) || (!previous.batch && row.batch))) continue;
      const failed = Number.isSafeInteger(row.failed) && row.failed > 0 ? row.failed : 0;
      row.failed = Math.max(failed, previous?.pack === row.pack ? previous?.failed ?? 0 : 0) || undefined;
      unique.set(row.id, row);
    }
    return [...unique.values()].filter((row) => (row.failed ?? 0) < 5);
  } catch {
    // Do not overwrite an unreadable queue, even if writes still happen to work.
    queueReadable = false;
    return sessionQueue = [];
  }
}
function savePendingTexturePacks(change: (rows: PendingTexturePack[]) => PendingTexturePack[]) {
  const rows = change(pendingTexturePacks());
  sessionQueue = rows;
  if (!queueReadable) return;
  try {
    localStorage.setItem(PENDING_TEXTURES, JSON.stringify(rows));
  } catch {
    // Keep serving the current session and retry the complete snapshot on the next change.
    console.warn("Texture Pack queue could not be saved for the next start");
  }
}
const settleTexturePack = (id: string) => savePendingTexturePacks((rows) => rows.filter((row) => row.id !== id));
// A batch is one RS activity. Persist the complete selection before publishing that activity,
// never reconstruct it from a newer library or move the active item to the back.
export function rememberTextureBatch(packs: readonly Pick<LibraryTexturePack, "id" | "name">[]) {
  const saved = pendingTexturePacks();
  const seen = new Set(saved.map((row) => row.id));
  const queue = saved.filter((row) => row.batch);
  for (const { id, name } of packs) {
    if (seen.has(id)) continue;
    seen.add(id);
    queue.push({ id, name, batch: true });
  }
  savePendingTexturePacks(() => [...saved.filter((row) => !row.batch), ...queue]);
  return packs.length ? queue : queue.filter((row) => !attemptedThisSession.has(row.id));
}
export const forgetTextureBatch = () => savePendingTexturePacks((rows) => rows.filter((row) => !row.batch));
const sameTextureRequest = (a: PendingTexturePack, b: PendingTexturePack) =>
  a.id === b.id && a.pack === b.pack && a.batch === b.batch;
function failedTexturePack(row: PendingTexturePack) {
  // The slot has already been released. A different variant may now own this id.
  savePendingTexturePacks((rows) => rows.flatMap((entry) => !sameTextureRequest(entry, row) ? [entry]
    : (entry.failed ?? 0) >= 4 ? [] : [{ ...entry, failed: (entry.failed ?? 0) + 1 }]));
}
// A single download started by the player may still hold the installer on wake.
export async function installQueuedTexturePack(row: PendingTexturePack, signal?: AbortSignal) {
  while (useTextureJob.getState().job && !signal?.aborted) {
    await new Promise<void>((resolve) => {
      const done = () => { unsubscribe(); signal?.removeEventListener("abort", done); resolve(); };
      const unsubscribe = useTextureJob.subscribe(({ job }) => { if (!job) done(); });
      signal?.addEventListener("abort", done, { once: true });
    });
  }
  if (signal?.aborted || !pendingTexturePacks().some((item) => sameTextureRequest(item, row))) return;
  const cancel = () => { void cancelTexturePack(row.id); };
  signal?.addEventListener("abort", cancel, { once: true });
  try { return await installTexturePack(row.id, row.name, row.pack, !row.batch, true); }
  catch (error) {
    if (!signal?.aborted) failedTexturePack(row);
    throw error;
  } finally { signal?.removeEventListener("abort", cancel); }
}
let resumedTexturePacks = false;
/** Once per start, from the main window: goes on with what the last session left halfway. */
export async function resumeTexturePacks() {
  if (resumedTexturePacks || !inApp()) return;
  resumedTexturePacks = true;
  const saved = pendingTexturePacks().filter((row) => !attemptedThisSession.has(row.id));
  for (const row of saved.filter((entry) => !entry.batch)) {
    void import("./api").then(({ api }) => api.log("info", `textures: going on with the pack for ${row.id}`)).catch(() => {});
    try { if ((await installQueuedTexturePack(row))?.state === "installed") gameDownloadNotice(row, "Texture Pack installed"); }
    catch (error) {
      void import("./api").then(({ api }) => api.log("warn", `textures: could not go on with ${row.id}: ${errorText(error)}`)).catch(() => {});
    }
  }
  if (saved.some((row) => row.batch)) {
    const { startTexturesBatch } = await import("./components/EmulationTexturesDownload");
    startTexturesBatch([], undefined, true);
  }
}

export async function installTexturePack(id: string, name: string, pack?: string, ownRow = true, queued = false) {
  if (useTextureJob.getState().job) throw new Error(t("Another Texture Pack is being installed"));
  attemptedThisSession.add(id);
  if (!queued) savePendingTexturePacks((rows) => {
    // Choosing another variant starts a new request. Retrying the same one
    // must not buy another five automatic downloads on subsequent startups.
    const failed = rows.find((row) => row.id === id && row.pack === pack)?.failed;
    return [...rows.filter((row) => row.id !== id), { id, name, pack, failed }];
  });
  stoppedTexturePacks.delete(id);
  useTextureJob.setState({ job: { id, phase: "download", received: 0, total: 0 } });
  // In the RS menu: the game the pack is for, with its cover, what is happening and how fast it downloads.
  const transfer = !ownRow ? { update: (_: Parameters<ReturnType<typeof trackActivityTransfer>["update"]>[0]) => {}, finish: () => {} } : trackActivityTransfer({ id: `textures:${id}`, kind: "batch", state: "queued", gameId: id,
    title: name, icon: "emulator",
    open: () => openAsterSettings("emulation", "emulation-textures-manage"),
    action: { kind: "cancel", run: () => { void cancelTexturePack(id); },
      confirmation: { title: t("Stop the Texture Pack download?"), description: name } } });
  let remove: (() => void) | undefined;
  const started = performance.now();
  let sample: DownloadSample | undefined;
  let speed: number | undefined;
  let speedExpiry: number | undefined;
  const staleMs = 2_000;
  let closed = false;
  let settled = false;
  try {
    remove = await listen<TextureProgress>("aster:texture-progress", ({ payload }) => {
      if (closed || payload.id !== id) return;
      const previous = useTextureJob.getState().job;
      // Parallel downloads report every 250 ms, even between bursts. A heartbeat
      // must neither move the sample forward nor extend the last speed's lifetime.
      if (sample && payload.phase === "download" && previous?.received === payload.received && previous.total === payload.total) return;
      window.clearTimeout(speedExpiry);
      const now = { received: payload.received, elapsedMs: performance.now() - started };
      if (payload.phase !== "download" || !sample || previous?.total !== payload.total || payload.received < previous.received) {
        sample = payload.phase === "download" ? now : undefined;
        speed = undefined;
      } else if (now.elapsedMs - sample.elapsedMs >= 100) {
        // Accumulate reports delivered together by the WebView. After a stall the
        // first new bytes give an interval average, independent of the old rate.
        const rate = downloadRate(sample, now);
        speed = rate === undefined || speed === undefined || now.elapsedMs - sample.elapsedMs >= staleMs
          ? rate : speed * .7 + rate * .3;
        sample = now;
      }
      const job = { ...payload, speed };
      useTextureJob.setState({ job });
      transfer.update({ state: payload.phase === "download" ? "running" : "processing", secondary: texturePhaseText(payload.phase), speed,
        progress: payload.phase === "download" ? activityProgress(payload.received, payload.total, "bytes") : undefined });
      if (speed !== undefined) speedExpiry = window.setTimeout(() => {
        if (closed || useTextureJob.getState().job !== job) return;
        speed = undefined;
        useTextureJob.setState({ job: { ...payload, speed } });
        transfer.update({ speed });
      }, staleMs);
    });
    if (stoppedTexturePacks.has(id)) throw new Error(t("Operation cancelled"));
    const installed = await invoke<TexturePack>("emulation_texture_install", { id, pack: pack ?? null, queued });
    settled = true;
    return installed;
  } finally {
    closed = true;
    window.clearTimeout(speedExpiry);
    remove?.();
    transfer.finish();
    if (settled || stoppedTexturePacks.delete(id)) settleTexturePack(id);
    useTextureJob.setState({ job: undefined });
  }
}

/** Setup and Settings share the same resumable RS operation. */
export async function downloadTexturePacks(packs: readonly LibraryTexturePack[]) {
  const { startTexturesBatch } = await import("./components/EmulationTexturesDownload");
  startTexturesBatch(packs, undefined, true);
}

export const scanEmulatorRoms =(root: string, profile: EmulatorProfile) =>
  invoke<EmulatorScan>("emulator_scan", { root, profile: nativeProfile(profile) });

export async function importEmulatorRoms(root: string, profile: EmulatorProfile, paths: string[], singleFile = false) {
  const games = await invoke<Game[]>("emulator_import", { root, profile: nativeProfile(profile), paths, singleFile });
  if (useStore.getState().settings?.aster?.emulation?.libraryRemoved) {
    const saved = await invoke<Settings>("get_settings").catch(() => undefined);
    const emulation = saved?.aster?.emulation;
    if (emulation && !emulation.libraryRemoved) {
      useStore.setState(({ settings }) => settings ? { settings: { ...settings, aster: { ...settings.aster, emulation } } } : {});
    }
  }
  return games;
}

export const createEmulatorProfile = (preset: EmulatorPreset): SavedEmulatorProfile => ({
  id: crypto.randomUUID(), name: preset.name, executable: "", extensions: [...preset.extensions],
  arguments: [...preset.arguments], kind: preset.kind, preset: preset.id,
});

export function parseRomExtensions(input: string) {
  const extensions = [...new Set(input.toLowerCase().split(/[\s,;]+/).filter(Boolean).map((value) => value.replace(/^\./, "")))];
  const isRom = (value: string) => /^[a-z0-9]{1,12}$/.test(value) && !/^(?:exe|dll|bat|cmd|ps1|lnk|url|msi|sys|scr)$/.test(value);
  return extensions.length && extensions.length <= 48 && extensions.every(isRom) ? extensions : null;
}

export function folderOf(path: string) {
  const last = Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/"));
  return last === 2 && path[1] === ":" ? path.slice(0, 3) : path.slice(0, Math.max(0, last));
}
export const emuPath = (path: string, extension: "exe" | "dll") =>
  /^(?:[a-z]:[\\/]|\\\\[^\\])/i.test(path) && path.toLowerCase().endsWith("." + extension);

function retroArchCoreSlots(args: readonly string[]) {
  const slots: { index: number; count: number; prefix: string; value: string }[] = [];
  const separator = args.indexOf("--");
  const end = separator < 0 ? args.length : separator;
  for (let index = 0; index < end; index += 1) {
    const option = args[index];
    if (option === "-c" || option === "--config" || option === "--appendconfig" || option === "--set-shader") {
      index += 1;
      continue;
    }
    if (option === "-L" || option === "--libretro") {
      const value = index + 1 < end ? args[index + 1] : undefined;
      const consumesValue = value !== undefined && !value.startsWith("-") && !/\{rom(?:Dir|Name)?\}/.test(value);
      slots.push({ index: index + 1, count: consumesValue ? 1 : 0, prefix: "", value: consumesValue ? value : "" });
      if (consumesValue) index += 1;
      continue;
    }
    const prefix = option.startsWith("--libretro=") ? "--libretro=" : option.startsWith("-L") ? "-L" : "";
    if (prefix) slots.push({ index, count: 1, prefix, value: option.slice(prefix.length) });
  }
  return slots;
}

const isStaticRetroArchCore = ({ prefix, value }: { prefix: string; value: string }) =>
  /\.dll$/i.test(value) && !/\{rom(?:Dir|Name)?\}/.test(value) && !(prefix === "-L" && value.startsWith("="));

export function retroArchCorePath(args: readonly string[] = []) {
  const selected = retroArchCoreSlots(args).findLast(({ value }) => value !== "");
  return selected && isStaticRetroArchCore(selected) ? selected.value : undefined;
}

export function withRetroArchCore(args: readonly string[], core: string) {
  const slots = retroArchCoreSlots(args);
  if (!slots.length) return core ? ["-L", core, ...args] : [...args];
  const last = slots.at(-1);
  if (core && last && isStaticRetroArchCore(last) && last.value.toLowerCase() === core.toLowerCase()) return [...args];
  const updated = [...args];
  for (const { index, count, prefix } of (core ? slots.slice(-1) : slots.filter(isStaticRetroArchCore).reverse())) {
    if (!core && prefix === "-L") updated.splice(index, count, "-L", "");
    else updated.splice(index, count, prefix + core);
  }
  return updated;
}
