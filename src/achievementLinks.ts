import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./api";
import type { Game } from "./types";

export type AchievementLinks = { retroUser: string; retroKeySaved: boolean; retroEmulators: boolean; rpcs3Folder: string; retroGame: number | null };
export const achievementLinks = (id?: string) => isTauri
  ? invoke<AchievementLinks>("achievement_link_status", { id: id ?? null })
  : Promise.resolve({ retroUser: "", retroKeySaved: false, retroEmulators: false, rpcs3Folder: "", retroGame: null });
export const linkRetroAchievements = (account: string, key: string, password = "") =>
  invoke("link_retro_achievements", { account, key, password: password || null });
export const setRpcs3TrophyFolder = (folder: string) => invoke("set_rpcs3_trophy_folder", { folder });
export const setRetroGame = (id: string, retroGame: number) => invoke("set_retro_game", { id, retroGame });

export const successStoryGame = (game: Game) => game.source === "battlenet" && game.sourceId.toLowerCase() === "wow";
export const chooseSuccessStoryProfile = (id: string) => invoke<void>("choose_success_story_profile", { id });

export function achievementSource(game: Game) {
  if (game.emulatorAchievements || game.emulationPlatform || game.id.startsWith("custom:emu-")) return true;
  return successStoryGame(game) || ["steam", "xbox", "epic", "gog", "ea"].includes(game.source);
}

export const RETRO_HOMEPAGE = "https://retroachievements.org/";
export const GALAXY = "https://www.gog.com/galaxy";
