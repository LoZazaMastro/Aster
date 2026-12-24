import { emulationConsoleName } from "./components/EmulationConsoleMark";
import { CORE_NAMES } from "./components/EmulatorNativeSettings";
import { retroArchCorePath } from "./emulator";
import type { Game } from "./types";

type Labelled = { name: string; preset?: string; platform?: string; arguments: readonly string[] };

/** Andrea, 18 Dec: «Se ci sono più console legate a retroarch non me le puoi mettere così! Metti almeno il nome
 *  della console dopo il nome Retroarch! Tipo "Retroarch - Nintendo 64 - nome del core"». Other emulators keep
 *  their own name. */
export function emulatorProfileLabel(profile: Labelled) {
  if (profile.preset !== "retroarch") return profile.name;
  const path = retroArchCorePath(profile.arguments);
  const file = path?.split(/[\\/]/).pop()?.replace(/\.dll$/i, "");
  const core = file ? CORE_NAMES[file.toLowerCase()]?.[1] ?? file.replace(/_libretro$/i, "") : "";
  const system = profile.platform ? emulationConsoleName(profile.platform) : "";
  const redundant = core && (system.toLowerCase() === core.toLowerCase() || system.toLowerCase().endsWith("(" + core.toLowerCase() + ")"));
  return [profile.name, system, redundant ? "" : core].filter(Boolean).join(" - ");
}

// Use the current ROM association, not the first profile for its console.
// Keep a dialog's real title and avoid disk reads as selection moves.
export function retroArchWindowLabel(
  entry: { title: string; gameId?: string | null; ownerHandle?: number; windows?: number },
  game: Pick<Game, "id" | "emulationProfileId" | "emulationPlatform"> | undefined,
  profiles?: readonly (Labelled & { id: string })[],
) {
  if (!game?.emulationProfileId || entry.gameId !== game.id || !game.id.startsWith("custom:emu-") ||
      entry.ownerHandle || (entry.windows ?? 1) !== 1 || !/^retroarch(?:\.exe)?(?:$|\s+(?:v?\d+\.\d+|[-|]\s))/i.test(entry.title.trim())) return;
  const profile = profiles?.find(item => item.id === game.emulationProfileId);
  if (profile?.preset !== "retroarch") return;
  if (game.emulationPlatform && profile.platform && game.emulationPlatform !== profile.platform) return;
  return emulatorProfileLabel({ ...profile, platform: profile.platform || game.emulationPlatform || undefined });
}

/** «E poi gli emulatori vanno messi in ordine alfabetico!» (same day). */
export function byEmulatorLabel(a: Labelled, b: Labelled) {
  return emulatorProfileLabel(a).localeCompare(emulatorProfileLabel(b), undefined, { sensitivity: "base", numeric: true });
}
