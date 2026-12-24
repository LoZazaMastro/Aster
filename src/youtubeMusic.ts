import { observeMusicLink, setMusicLink } from "./serviceLinks";
import { invoke } from "@tauri-apps/api/core";
import { catalogRequest, clearProviderCatalogCache } from "./providerCatalogCache";
import { isTauri } from "./api";
import { publishRemoteVolume } from "./musicPlayer";
import type { MusicOptions, MusicQueueChange, MusicQueueSnapshot, MusicTransport } from "./musicPlayer";

export type YouTubeMusicPhase = "idle" | "waiting" | "verifying" | "connected" | "closed" | "consent" | "timedOut" | "failed";
export interface YouTubeMusicStatus { phase: YouTubeMusicPhase }

export interface YouTubeMusicItem {
  section?: string | null;
  description?: string | null;
  background?: string | null;
  portrait?: string | null;
  id: string;
  title: string;
  subtitle?: string | null;
  art?: string | null;
  kind: "track" | "album" | "playlist" | "artist";
  path: string;
  /** What the catalogue knows besides the row's own text: its shelf, artist, album and length (seconds). */
  more?: { shelf?: string; artist?: string; artistId?: string; album?: string; albumId?: string; duration?: number } | null;
}
export const youtubeLibraryPaths: Record<"all" | YouTubeMusicItem["kind"], string | undefined> = {
  all: undefined, track: "/library/songs", album: "/library/albums", artist: "/library/artists", playlist: "/library/playlists",
};

export type YouTubeMusicPlayer = MusicOptions & {
  title: string; artist: string; album?: string | null; cover?: string | null;
  playing: boolean; elapsed: number; duration: number; canShuffle: boolean; canRepeat: boolean;
};

export const youtubeMusicStart = (): Promise<YouTubeMusicStatus> => {
  clearProviderCatalogCache("youtubeMusic");
  return isTauri ? invoke("youtube_music_start") : Promise.resolve({ phase: "failed" });
};
let lastPhase: YouTubeMusicPhase | undefined;
function trackAccount(status: YouTubeMusicStatus) {
  if (lastPhase === "connected" && status.phase !== "connected") clearProviderCatalogCache("youtubeMusic");
  lastPhase = status.phase;
  return status;
}
export const youtubeMusicStatus = (): Promise<YouTubeMusicStatus> =>
  isTauri ? observeMusicLink("youtubeMusic", invoke<YouTubeMusicStatus>("youtube_music_status"), value => value?.phase === "connected").then(trackAccount) : Promise.resolve({ phase: "idle" });
export const youtubeMusicVerify = (): Promise<YouTubeMusicStatus> =>
  isTauri ? observeMusicLink("youtubeMusic", invoke<YouTubeMusicStatus>("youtube_music_status", { verify: true }), value => value?.phase === "connected").then(trackAccount) : Promise.resolve({ phase: "failed" });
export const youtubeMusicCancel = (): Promise<YouTubeMusicStatus> =>
  isTauri ? invoke("youtube_music_cancel") : Promise.resolve({ phase: "idle" });
export const youtubeMusicConsent = () => invoke<boolean>("youtube_music_consent");
export async function disconnectYouTubeMusic() {
  const result = await invoke<YouTubeMusicStatus>("youtube_music_disconnect");
  setMusicLink("youtubeMusic", false);
  clearProviderCatalogCache("youtubeMusic");
  return trackAccount(result);
}
/** Lists the service gave before their end (thousands of tracks): read again on the next visit, when the rest has arrived. */
const partialLists = new Set<string>();
export const youtubeMusicPartial = (path?: string) => !!path && partialLists.has(path);
export const youtubeMusicBrowse = (section: "home" | "library", query?: string, path?: string): Promise<YouTubeMusicItem[]> =>
  isTauri ? catalogRequest("youtubeMusic", JSON.stringify(["shelves-v4", section, query, path]), async () => {
    const items = await invoke<YouTubeMusicItem[]>("youtube_music_browse", { section, query: query ?? null, path: path ?? null });
    if (path) {
      if (await invoke<boolean>("youtube_music_partial", { path }).catch(() => false)) partialLists.add(path);
      else partialLists.delete(path);
    }
    return items;
  }, () => !youtubeMusicPartial(path)) : Promise.resolve([]);
export const youtubeMusicOpen = (path: string, queue: YouTubeMusicItem[] = []): Promise<void> =>
  isTauri ? invoke<void>("youtube_music_open", { path, queue }) : Promise.reject("youtube-music-browser");
export const youtubeMusicPlayer = (change?: Partial<MusicOptions> & { position?: number; action?: MusicTransport | "pause" | "play" }): Promise<YouTubeMusicPlayer | null> =>
  isTauri ? invoke<YouTubeMusicPlayer | null>("youtube_music_player", { change: change ?? null }).then(player => publishRemoteVolume("youtubeMusic", change?.volume, player)) : Promise.resolve(null);
export const youtubeMusicQueue = (change?: MusicQueueChange) => isTauri
  ? invoke<MusicQueueSnapshot | null>("youtube_music_queue", { change: change ?? null })
  : Promise.resolve(null);
