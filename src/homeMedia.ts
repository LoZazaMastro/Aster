import { t } from "./i18n";
import type { AsterSettings, HomeMedia, MusicFolder } from "./types";

export const HOME_MEDIA: { id: HomeMedia; label: string; icon: string }[] = [
  { id: "music", label: "Music", icon: "music" },
  { id: "spotify", label: "Spotify", icon: "spotify" },
  { id: "youtubeMusic", label: "YouTube Music", icon: "youtubeMusic" },
  { id: "streaming", label: "Stremio", icon: "stremio" },
];

export const MEDIA_ICONS = [
  ["music", "Music"], ["spotify", "Spotify"], ["youtubeMusic", "YouTube Music"], ["video", "Streaming"],
  ["folderMusic", "Music folder"], ["playlist", "Playlist"], ["collection", "Folder"],
  ["folderOpen", "Open folder icon"], ["folderHeart", "Favorites folder"], ["folderStar", "Starred folder"],
  ["folderCode", "Code folder"], ["folderBolt", "Quick access folder"], ["folderSearch", "Search folder"], ["folderShare", "Shared folder"],
];

export function musicFolders(prefs?: AsterSettings): MusicFolder[] {
  if (prefs?.musicFolders) return prefs.musicFolders;
  const path = prefs?.musicFolder;
  if (!path) return [];
  return [{ id: "local-library", path, name: path.split(/[\\/]/).filter(Boolean).at(-1) ?? t("Music") }];
}
