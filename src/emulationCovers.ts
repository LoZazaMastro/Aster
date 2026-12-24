import { useEffect, useState } from "react";
import { api } from "./api";
import { useStore } from "./store";
import type { Game } from "./types";

/** Until a console's covers are measured: the usual portrait case. */
export const PORTRAIT_ASPECT = 2 / 3;

let measured: Record<string, number> = {};
let measuredFor = "";
let pending: { signature: string; request: Promise<Record<string, number>> } | undefined;

// One reading of the covers for each list of games, shared by every grid and panel that asks.
const signatures = new WeakMap<Game[], string>();
function coversOf(games: Game[]) {
  let signature = signatures.get(games);
  if (signature === undefined) {
    const covers: [string, string][] = [];
    for (const game of games) {
      const cover = game.art.cover[0];
      if (game.emulationPlatform && cover) covers.push([game.emulationPlatform, cover]);
    }
    signatures.set(games, signature = JSON.stringify(covers));
  }
  return signature;
}

function measureBoxAspects(signature: string) {
  if (pending?.signature === signature) return pending.request;
  const request = api.emulationCoverAspects().finally(() => {
    if (pending?.request === request) pending = undefined;
  });
  pending = { signature, request };
  return request;
}

/**
 * Width to height of each console's boxes, as LaunchBox scanned them (Andrea, 9 Dec: the PS3's are
 * shorter, the 3DS's almost square). Measured by Aster on the covers it saved, again when they change.
 */
export function useEmulationCoverAspects(enabled: boolean) {
  const games = useStore((state) => state.games);
  const signature = enabled ? coversOf(games) : "";
  const [aspects, setAspects] = useState(measured);
  useEffect(() => {
    if (!signature) return;
    if (pending?.signature !== signature) pending = undefined;
    if (signature === measuredFor) { setAspects(measured); return; }
    let current = true;
    void measureBoxAspects(signature).then((found) => {
      if (!current) return;
      measured = found;
      measuredFor = signature;
      setAspects(found);
    }, () => {});
    return () => { current = false; };
  }, [signature]);
  return aspects;
}

// Square boxes and boxes on their side, whatever the covers on this PC happen to measure.
const WIDE_CONSOLES = new Set(["snes", "n64", "ps1", "ps3", "gb", "gbc", "gba", "nds", "3ds", "dreamcast"]);

/** Consoles whose boxes are about as wide as tall, or wider: fewer of them go in a row, so they show larger. */
export function hasWideBoxes(aspects: Record<string, number>, console?: string | null) {
  return !!console && (WIDE_CONSOLES.has(console) || (aspects[console] ?? 0) >= .85);
}

/** The box shape of a console, or the usual portrait one while it isn't known. */
export function consoleAspect(aspects: Record<string, number>, console?: string | null) {
  const value = console ? aspects[console] : undefined;
  return value && value >= .4 && value <= 2.5 ? value : PORTRAIT_ASPECT;
}
