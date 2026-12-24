import { invoke } from "@tauri-apps/api/core";
import type { DiscoveredRomPlatform } from "./emulator";
import type { EmulationPreferences } from "./types";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type { EmulationGraphicsPreferences } from "./types";

export const emulationPathKey = (path: string) => path.replaceAll("/", "\\").replace(/[\\]+$/, "").toLowerCase();

export const createEmulationLibrary = (parent: string) => invoke<string>("create_emulation_library", { parent });

export function reviewedEmulationPaths(paths: string[], platform: string, preferences: EmulationPreferences | undefined) {
  if (!preferences) return paths;
  const excluded = new Set((preferences.excluded ?? []).map(emulationPathKey));
  const disabledRoots = preferences.enabled?.[platform] === false
    ? (preferences.reviewedRoots ?? []).map((path) => emulationPathKey(path) + "\\") : [];
  return paths.filter((path) => {
    const key = emulationPathKey(path);
    return !excluded.has(key) && !disabledRoots.some((root) => key.startsWith(root));
  });
}

export function uniqueEmulationRoots(roots: readonly string[]): string[] {
  const paths = new Map<string, string>();
  for (const root of roots) {
    if (typeof root !== "string" || !root.trim()) continue;
    const key = emulationPathKey(root);
    if (!paths.has(key)) paths.set(key, root);
  }
  return [...paths.values()];
}

export function configuredEmulationRoots(
  preferences?: Pick<EmulationPreferences, "roots" | "reviewedRoots" | "libraryRemoved">,
  profiles: readonly { folder?: string; discoveredFolder?: string }[] = [],
): string[] {
  const roots = preferences?.libraryRemoved ? [] : uniqueEmulationRoots(preferences?.roots ?? []);
  if (roots.length) return roots;
  const reviewed = preferences?.libraryRemoved ? [] : uniqueEmulationRoots(preferences?.reviewedRoots ?? []);
  if (reviewed.length) return reviewed;

  // Older profiles may only record a system folder. Scan its siblings in a ROMs layout.
  return uniqueEmulationRoots(profiles.map(({ discoveredFolder, folder }) => {
    const path = discoveredFolder || folder || "";
    return path.match(/^(.+[\\/]roms)(?:[\\/]|$)/i)?.[1] ?? path;
  }));
}

export function emulationBiosSource(folders: readonly string[], roots: readonly string[], location?: string): string | undefined {
  const normalize = (path: string) => path.replaceAll("/", "\\").replace(/\\+$/, "");
  const known = new Map(uniqueEmulationRoots(folders).map(folder => [
    emulationPathKey(normalize(folder).replace(/\\bios$/i, "")), folder,
  ]));
  const candidateRoots = uniqueEmulationRoots(roots);
  if (!location) {
    if (known.size === 1) return known.values().next().value;
    return candidateRoots.length === 1 ? normalize(candidateRoots[0]) + "\\bios" : undefined;
  }

  const local = normalize(location);
  const key = emulationPathKey(local);
  const layoutRoot = local.match(/^(.*)\\roms(?:\\|$)/i)?.[1];
  const layoutRoms = layoutRoot && emulationPathKey(layoutRoot) + "\\roms";
  const root = uniqueEmulationRoots([...candidateRoots, ...known.keys(), layoutRoot ?? ""]).filter(path => {
    const base = emulationPathKey(path);
    const romFolder = layoutRoms && (base === layoutRoms || base.startsWith(layoutRoms + "\\"));
    return (!romFolder || known.has(base)) && (key === base || key.startsWith(base + "\\"));
  }).sort((a, b) => b.length - a.length)[0];
  if (root) return known.get(emulationPathKey(root)) ?? normalize(root) + "\\bios";
}

export type EmulationConsole = {
  id: string;
  name: string;
  manufacturer: string;
  year: number | null;
  icon: string;
  aliases: string[];
  uniqueExtensions: string[];
  sharedExtensions: string[];
  defaultEmulator: string;
  alternatives: string[];
  legacyPreset: string | null;
  bios: {
    name: string;
    filename: string | null;
    sizes: number[];
    sha256: string | null;
    region: string | null;
    required: boolean;
    viaEmulator: boolean;
  }[];
  graphics: {
    internalResolution: boolean;
    widescreen: boolean;
    filters: boolean;
  };
};

export type EmulationRom = {
  path: string;
  name: string;
  platform: string | null;
  emulator: string | null;
  evidence: "signature" | "folder" | "extension" | "ambiguous";
  candidates: string[];
  discs: string[];
  discNumber?: number;
  missingParts?: boolean;
  region: string | null;
  serial?: string;
  metadata?: {
    title: string;
    databaseId?: number;
    year?: number | null;
    publisher?: string | null;
    developer?: string | null;
    covers: string[];
    arcadeCoverKind?: "box" | "flyer" | "reconstruction" | "fanart";
    squareCovers?: string[];
    backgrounds: string[];
    logos?: string[];
  };
};

export type RomFileInspection = {
  game: EmulationRom;
  console: string | null;
  missingParts: boolean;
  platform: DiscoveredRomPlatform | null;
};

export const inspectEmulationRom = (path: string, platform?: string) =>
  invoke<RomFileInspection>("emulation_inspect_rom", { path, platform });

export type EmulationCatalogScan = {
  roots: string[];
  games: EmulationRom[];
  issues: { path: string; kind: "unavailable" | "partiallyUnreadable" | "network" }[];
  visited: number;
  reused: number;
  truncated: boolean;
  cancelled: boolean;
  emulatorIssues?: string[];
};

export type EmulationScanProgress = {
  scanId: string;
  sequence: number;
  phase: "scanning" | "emulators" | "metadata" | "artwork" | "finished" | "cancelled";
  root: string;
  visited: number;
  found: number;
  reused: number;
  batch: EmulationRom[];
  artwork?: { done: number; total: number };
  emulator?: { preset: string; received: number; total: number; count?: number };
};

type ScanOptions = {
  roots: string[];
  includeDefaultRoots: boolean;
  prepareEmulators?: boolean;
  platform?: string;
  onProgress?: (progress: EmulationScanProgress) => void;
};

export type EmulationScanHandle = {
  id: string;
  result: Promise<EmulationCatalogScan>;
  cancel: () => void;
};

export function emulationCatalog() {
  return invoke<EmulationConsole[]>("emulation_catalog");
}

export function startEmulationCatalogScan({
  roots,
  includeDefaultRoots,
  prepareEmulators,
  platform,
  onProgress,
}: ScanOptions): EmulationScanHandle {
  const id = crypto.randomUUID();
  let unlisten: UnlistenFn | undefined;
  let sequence = 0;
  let started = false;
  let cancelled = false;
  let finished = false;

  async function detachProgress() {
    const stop = unlisten;
    unlisten = undefined;
    await stop?.();
  }

  async function requestCancellation() {
    while (!finished) {
      if (await invoke<boolean>("emulation_cancel_scan", { scanId: id })) return;
      if (finished) return;
      // Cancellation can reach Rust before the scan registers on the native thread.
      await new Promise<void>((resolve) => setTimeout(resolve, 50));
    }
  }

  async function run(): Promise<EmulationCatalogScan> {
    try {
      unlisten = await listen<EmulationScanProgress>("aster:rom-scan-progress", ({ payload }) => {
        if (cancelled || finished || payload.scanId !== id ||
            !Number.isSafeInteger(payload.sequence) || payload.sequence <= sequence) return;
        sequence = payload.sequence;
        onProgress?.(payload);
      }, { target: "main" });
      if (cancelled) {
        return { roots: [], games: [], issues: [], visited: 0, reused: 0, truncated: false, cancelled: true };
      }

      started = true;
      const scan = await invoke<EmulationCatalogScan>("emulation_scan_catalog", {
        roots, includeDefaultRoots, scanId: id, prepareEmulators, platform,
      });
      return cancelled ? { ...scan, cancelled: true } : scan;
    } finally {
      finished = true;
      await detachProgress().catch(() => undefined);
    }
  }

  return {
    id,
    result: run(),
    cancel() {
      if (cancelled || finished) return;
      cancelled = true;
      void detachProgress().catch(() => undefined);
      if (started) void requestCancellation().catch(() => undefined);
    },
  };
}
