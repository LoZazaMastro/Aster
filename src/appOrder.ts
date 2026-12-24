import type { Game } from "./types";

type Used = Pick<Game, "id" | "lastPlayed">;

/**
 * The Apps shelf: the app used last comes first, always. The name order (and its "Sort as"), passed in as
 * `byName`, only settles apps used at the same second, and those never opened, which follow the used ones.
 */
export function compareAppsByUse<T extends Used>(a: T, b: T, byName: (a: T, b: T) => number): number {
  return (b.lastPlayed ?? 0) - (a.lastPlayed ?? 0) || byName(a, b);
}

/**
 * An app asked to open whose program hasn't appeared yet. The row is added before the request and goes when
 * the launch fails or times out, or turns into a detected one when the program is there.
 */
export function appStarting(running: readonly { id: string; detected: boolean }[], id: string): boolean {
  return running.some((entry) => entry.id === id && !entry.detected);
}

/** The app just opened or brought back takes the newest date, so it leads the shelf without a library read. */
export function stampAppUse<T extends Used>(games: T[], id: string, usedAt: number): T[] {
  return games.map((entry) => entry.id === id && (entry.lastPlayed ?? 0) < usedAt ? { ...entry, lastPlayed: usedAt } : entry);
}
