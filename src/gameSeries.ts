import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "./api";
import { cleanTitle, type GameSeries } from "./sagaOrder";
import type { Game } from "./types";

/** The IGDB collections and first release of the library's games (src-tauri/src/game_series.rs), by clean title.
 *  What isn't known yet is looked up in the background; the answer grows as it comes. */
const known = new Map<string, GameSeries>();

export function useGameSeries(games: readonly Game[]): ReadonlyMap<string, GameSeries> {
  const [version, setVersion] = useState(0);
  const titles = useMemo(() => [...new Set(games.map((game) => cleanTitle(game.name)).filter(Boolean))].sort(), [games]);
  const key = titles.join("\n");
  useEffect(() => {
    if (!isTauri || !titles.length) return;
    let live = true;
    const ask = () => invoke<Record<string, GameSeries>>("game_series", { titles }).then((answer) => {
      if (!live) return;
      for (const [title, series] of Object.entries(answer)) known.set(title, series);
      setVersion((n) => n + 1);
    }, () => {});
    void ask();
    // More arrives while the background lookup runs.
    let timer = 0;
    const stop = listen("game-series", () => { window.clearTimeout(timer); timer = window.setTimeout(ask, 800); });
    return () => { live = false; window.clearTimeout(timer); void stop.then((off) => off()); };
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  return useMemo(() => new Map(known), [version]); // eslint-disable-line react-hooks/exhaustive-deps
}
