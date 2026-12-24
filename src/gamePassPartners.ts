import type { Game } from "./types";

export function gamePassPartner(game: Game) {
  if (!game.tags?.includes("external")) return;
  const source = game.tags.find(tag => tag.startsWith("partner:"))?.slice(8);
  if (source === "ea" || source === "ubisoft" || source === "battlenet" || source === "riot") return source;
  if (game.tags.includes("eaplay")) return "ea";
}

function partnerKey(source: string, name: string) {
  const title = name.replace(/[™®©'’]/gu, "").normalize("NFKD").toLowerCase()
    .replace(/\p{M}/gu, "").replace(/[^\p{L}\p{N}]+/gu, " ").trim()
    .replace(/(?: (?:for windows|for pc|pc|standard edition|windows))+$/, "");
  return title ? source + ":" + title : "";
}

/** Use the partner's real offer id, never a Microsoft product id. Distinct editions
 * and ambiguous matches stay on the publisher handoff. */
export function partnerLibrary(games: Game[]) {
  const entries = new Map<string, { installed: boolean; game?: Game }>();
  for (const game of games) {
    if (game.source !== "ea" && game.source !== "ubisoft" && game.source !== "battlenet") continue;
    if (!game.sourceId || game.tags?.includes("store")) continue;
    const key = partnerKey(game.source, game.name);
    if (!key) continue;
    const prev = entries.get(key);
    if (!prev || (!prev.installed && game.installed)) entries.set(key, { installed: game.installed, game });
    else if (prev.installed === game.installed && prev.game?.id !== game.id) prev.game = undefined;
  }
  return (listing: Game) => {
    const source = gamePassPartner(listing);
    return source && entries.get(partnerKey(source, listing.name))?.game;
  };
}
