import { isTauri } from "./api";
import { stremioMock } from "./stremioMockGate";
import { useServiceLinks } from "./serviceLinks";
import { notify } from "./notifications";
import { useEffect } from "react";
import { create } from "zustand";
import type { Meta } from "./stremio";
import type { CinemaAccountEntry } from "./asterApi";

export type CinemaItem = { meta: Meta; addon?: string };
export type CinemaHistory = CinemaItem & { videoId: string; videoTitle: string; position: number; duration: number; updated: number };
export type CinemaWatched = { id: string; updated: number; sessions: number };

const libraryKey = "aster.cinema.library";
const historyKey = "aster.cinema.history";
const watchedKey = "aster.cinema.watched";
export const cinemaId = ({ meta }: CinemaItem) => `${meta.type}:${meta.id}`;

function readList<T>(key: string): T[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? "[]");
    return Array.isArray(value) ? value : [];
  } catch { return []; }
}

function saveList<T>(key: string, values: T[]) {
  try { localStorage.setItem(key, JSON.stringify(values)); } catch {}
}

const accountKey = "aster.cinema.synced-library";
export const cinemaPosterCacheName = (profile: string) => `aster-cinema-posters-v1-${profile}`;

export function adoptLegacyCinemaLibrary(profile: string) {
  try {
    for (const base of [libraryKey, historyKey, watchedKey]) {
      const legacy = localStorage.getItem(base);
      if (legacy === null) continue;
      const scoped = `${base}.${profile}`;
      if (localStorage.getItem(scoped) === null) localStorage.setItem(scoped, legacy);
      localStorage.removeItem(base);
    }
    for (const legacy of Object.keys(localStorage).filter(key => key.startsWith("aster.resume."))) {
      const scoped = `aster.cinema.resume.${profile}.${legacy.slice("aster.resume.".length)}`;
      if (localStorage.getItem(scoped) === null) localStorage.setItem(scoped, localStorage.getItem(legacy)!);
      localStorage.removeItem(legacy);
    }
  } catch { /* Storage may be disabled. */ }
}

export function clearCinemaProfile(profile: string) {
  try {
    for (const key of [accountKey, libraryKey, historyKey, watchedKey]) localStorage.removeItem(`${key}.${profile}`);
    for (const key of Object.keys(localStorage).filter(key => key.startsWith(`aster.cinema.resume.${profile}.`))) localStorage.removeItem(key);
    void window.caches?.delete(cinemaPosterCacheName(profile)).catch(() => {});
  } catch { /* Storage may be disabled. */ }
}

export const readCinemaAccount = (profile: string) => readList<CinemaAccountEntry>(`${accountKey}.${profile}`).filter((entry) => entry?.id && entry.name);
export const saveCinemaAccount = (profile: string, entries: CinemaAccountEntry[]) => saveList(`${accountKey}.${profile}`, entries);
export const readCinemaLibrary = (profile: string) => readList<CinemaItem>(`${libraryKey}.${profile}`).filter((entry) => entry?.meta?.id && entry.meta.name);
export const saveCinemaLibrary = (profile: string, items: CinemaItem[]) => saveList(`${libraryKey}.${profile}`, items);
export const readCinemaHistory = (profile: string) => readList<CinemaHistory>(`${historyKey}.${profile}`).filter((item) =>
  item?.meta?.id && item.videoId && Number.isFinite(item.position) && Number.isFinite(item.duration));
export const saveCinemaHistory = (profile: string, items: CinemaHistory[]) => saveList(`${historyKey}.${profile}`, items);
export const readCinemaWatched = (profile: string) => readList<CinemaWatched>(`${watchedKey}.${profile}`).filter((item) =>
  typeof item?.id === "string" && Number.isFinite(item.updated) && Number.isInteger(item.sessions));
export const saveCinemaWatched = (profile: string, items: CinemaWatched[]) => saveList(`${watchedKey}.${profile}`, items);
export const cinemaLibrarySorts = ["recent", "last-watched", "title", "most-watched"] as const;
export const cinemaSeekIntervals = Array.from({ length: 12 }, (_, index) => (index + 1) * 5);
export const cinemaShoulderSeekIntervals = Array.from({ length: 60 }, (_, index) => (index + 1) * 5);

let fullscreenTransition = Promise.resolve();
const useCinemaScreens = create(() => ({ count: 0 }));
export const useCinemaPlayerOpen = () => useCinemaScreens(state => state.count > 0);
let restoreWindow = false;

function reconcileFullscreen() {
  fullscreenTransition = fullscreenTransition.then(async () => {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    const window = getCurrentWindow();
    if (useCinemaScreens.getState().count && !await window.isFullscreen()) {
      if (!useCinemaScreens.getState().count) return;
      await window.setFullscreen(true);
      restoreWindow = true;
    } else if (!useCinemaScreens.getState().count && restoreWindow) {
      await window.setFullscreen(false);
      restoreWindow = false;
    }
  }).catch(() => {});
}

/**
 * A film or an episode starts (streamed or downloaded): the user's music stops, whichever
 * player it is on — local, Spotify (Connect or the desktop app) or YouTube Music.
 */
function stopMusicForFilm() {
  void import("./music").then(({ stopTrack }) => stopTrack()).catch(() => {});
  if (!isTauri) return;
  void import("./youtubeMusic").then(({ youtubeMusicPlayer }) => youtubeMusicPlayer({ action: "pause" })).catch(() => {});
  void import("./asterApi").then(async ({ mediaSession }) => {
    const connect = await mediaSession(undefined, false, "spotifyConnect").catch(() => null);
    if (connect?.playing) await mediaSession("pause", false, "spotifyConnect").catch(() => {});
    const desktop = await mediaSession(undefined, false, "spotifyDesktop").catch(() => null);
    if (desktop?.playing) await mediaSession("pause", false, "spotifyDesktop").catch(() => {});
  }).catch(() => {});
}

/** Keep fullscreen held from the initial loading screen until playback closes. */
export function useCinemaFullscreen(open: boolean) {
  useEffect(() => {
    if (!open) return;
    stopMusicForFilm();
    useCinemaScreens.setState(state => ({ count: state.count + 1 }));
    if (isTauri) reconcileFullscreen();
    return () => {
      useCinemaScreens.setState(state => ({ count: state.count - 1 }));
      if (isTauri) reconcileFullscreen();
    };
  }, [open]);
}

type CinemaDownloadMedia = {
  type: string; title: string; poster?: string; background?: string; logo?: string; releaseInfo?: string;
  season?: number; episode?: number; episodeTitle?: string; thumbnail?: string;
};
type DownloadArtwork = { poster?: string; background?: string; logo?: string; thumbnail?: string };

export type CinemaDownloadRequest = {
  title: string;
  folder?: string;
  transient?: boolean;
  magnet?: string;
  infoHash?: string;
  fileIdx?: number;
  trackers?: string[];
  mediaId?: string;
  videoId?: string;
  media?: CinemaDownloadMedia;
};
export type CinemaDownload = {
  id: string;
  title: string;
  folder: string;
  status: "queued" | "resolving" | "downloading" | "paused" | "complete" | "error";
  received: number;
  total?: number | null;
  path?: string | null;
  speed?: number | null;
  streamable?: boolean;
  transient?: boolean;
  error?: string | null;
  mediaId?: string | null;
  videoId?: string | null;
  media?: CinemaDownloadMedia | null;
  artwork?: DownloadArtwork | null;
  peers?: { connected: number; seeders: number; uploaded: number } | null;
};

export function cinemaEpisodeDownload(job: CinemaDownload) {
  if (!job.mediaId || job.media?.type === "movie") return null;
  const legacy = job.videoId?.startsWith(`${job.mediaId}:`) ? /^(\d+):(\d+)$/.exec(job.videoId.slice(job.mediaId.length + 1)) : null;
  if (job.media?.type !== "series" && !legacy) return null;
  return {
    season: job.media?.season ?? (legacy ? Number(legacy[1]) : undefined),
    episode: job.media?.episode ?? (legacy ? Number(legacy[2]) : undefined),
  };
}

export const cinemaDownloadsAvailable = isTauri || !!stremioMock;
async function cinemaInvoke<T>(command: string, args?: Record<string, unknown>) {
  if (stremioMock) return (await stremioMock).mockCinemaInvoke<T>(command, args);
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(command, args);
}
export async function cinemaDownloadTelemetry(id: string): Promise<CinemaDownload | undefined> {
  if (!cinemaDownloadsAvailable) return undefined;
  return (await cinemaInvoke<CinemaDownload | null>("cinema_torrent_telemetry", { id })) ?? undefined;
}
export async function cinemaMpvTarget(id?: string) {
  return isTauri ? await cinemaInvoke<{ wid: string; file: string | null } | null>("cinema_mpv_target", { id }) : null;
}
let jobsRevision = 0;
export async function cinemaDownloadJobs(): Promise<CinemaDownload[]> {
  if (!cinemaDownloadsAvailable) return [];
  const revision = ++jobsRevision;
  const jobs = await cinemaInvoke<CinemaDownload[]>("cinema_torrent_jobs");
  if (revision === jobsRevision) {
    const cinemaOffline = jobs.some(job => job.status === "complete" && !job.transient);
    if (cinemaOffline !== useServiceLinks.getState().cinemaOffline) useServiceLinks.setState({ cinemaOffline });
  }
  return jobs;
}

export function watchCinemaDownloadCompletions() {
  const key = "aster.cinema.completedNotices";
  let stored: unknown;
  try { stored = JSON.parse(localStorage.getItem(key) ?? "[]"); } catch { /* Storage is optional. */ }
  const seen = new Set<string>(Array.isArray(stored) ? stored.filter(id => typeof id === "string") : []);
  const previousSession = [...seen];
  let active = true;
  let unlisten: (() => void) | undefined;
  function remember() {
    try { localStorage.setItem(key, JSON.stringify([...seen])); } catch { /* Keep session deduplication. */ }
  }
  function completed(job: CinemaDownload) {
    if (!active || job.transient || job.status !== "complete") return;
    if (!useServiceLinks.getState().cinemaOffline) useServiceLinks.setState({ cinemaOffline: true });
    if (seen.has(job.id)) return;
    seen.add(job.id);
    notify({ key: "Download complete" }, "good", "stremio", false, { detail: job.title, eventId: job.id });
    remember();
  }
  void (async () => {
    const { listen } = await import("@tauri-apps/api/event");
    unlisten = await listen<CinemaDownload>("cinema-download-completed", event => completed(event.payload));
    if (!active) { unlisten(); return; }
    const jobs = await cinemaDownloadJobs();
    if (!active) return;
    const retained = new Set(jobs.map(job => job.id));
    for (const id of previousSession) if (!retained.has(id)) seen.delete(id);
    remember();
    jobs.forEach(completed);
  })().catch(error => console.warn("Cinema download notifications", error));
  return () => { active = false; unlisten?.(); };
}
/** Downloads still on their way, for the pill in the top bar; `openDownloads` asks the Stremio tab for its Downloads page. */
export const useCinemaDownloadActivity = create<{ jobs: CinemaDownload[]; openDownloads: number; confirmedAt: number }>(() => ({ jobs: [], openDownloads: 0, confirmedAt: 0 }));
const inProgress = (job: CinemaDownload) => !job.transient && (job.status === "queued" || job.status === "resolving" || job.status === "downloading");
/** What the top bar calls a download: the film, or the series with its season and episode. */
export function cinemaDownloadName(job: CinemaDownload) {
  const episode = cinemaEpisodeDownload(job);
  if (!episode) return job.media?.title || job.title;
  const series = job.media?.title ?? job.title.split(" · ")[0];
  return episode.season != null && episode.episode != null
    ? `${series} · ${episode.season}x${String(episode.episode).padStart(2, "0")}` : job.title || series;
}
let activityTimer: number | undefined;
let activityWatchers = 0;
let activityRevision = 0;
async function refreshCinemaDownloadActivity() {
  window.clearTimeout(activityTimer);
  activityTimer = undefined;
  if (!activityWatchers) return;
  const revision = ++activityRevision;
  let { jobs: active, confirmedAt } = useCinemaDownloadActivity.getState();
  try {
    active = (await cinemaDownloadJobs()).filter((job) => inProgress(job) || !job.transient && job.status === "paused");
    confirmedAt = performance.now();
  }
  catch (error) { console.warn("Cinema download activity", error); }
  if (!activityWatchers || revision !== activityRevision) return;
  useCinemaDownloadActivity.setState({ jobs: active, confirmedAt });
  window.clearTimeout(activityTimer);
  // Nothing on its way: a slow look is enough, since starting or resuming a download refreshes at once.
  activityTimer = window.setTimeout(() => void refreshCinemaDownloadActivity(), active.some(inProgress) ? 1500 : 20000);
}
export function watchCinemaDownloadActivity() {
  if (!cinemaDownloadsAvailable) return undefined;
  activityWatchers++;
  void refreshCinemaDownloadActivity();
  return () => {
    if (--activityWatchers) return;
    activityRevision++;
    window.clearTimeout(activityTimer);
    activityTimer = undefined;
  };
}
export const addCinemaDownload = (request: CinemaDownloadRequest) =>
  cinemaInvoke<CinemaDownload>("cinema_torrent_enqueue", { request }).finally(() => void refreshCinemaDownloadActivity());
export const actCinemaDownload = (id: string, action: "pause" | "resume" | "remove" | "delete" | "cancel") =>
  cinemaInvoke<void>("cinema_torrent_action", { id, action }).finally(() => void refreshCinemaDownloadActivity());
export const relocateCinemaDownloads = (folder: string) => cinemaInvoke<string>("cinema_torrent_relocate", { folder });

declare module "./types" {
  interface AsterSettings {
    cinemaDownloadFolder?: string;
    cinemaTorrentProfile?: "balanced" | "fast" | "ultra";
    cinemaDownloadSort?: "date" | "title" | "year";
    cinemaLibraryType?: "all" | "movie" | "series";
    cinemaLibrarySort?: typeof cinemaLibrarySorts[number];
    cinemaSeekSeconds?: number;
    cinemaShoulderSeekSeconds?: number;
    cinemaPlaybackStatistics?: boolean;
    /** The trailer of the title in focus behind it, muted. On unless switched off. */
    cinemaBackdropTrailers?: boolean;
    /** The sound of those trailers, with Aster's music stepping back meanwhile; on unless turned off. */
    cinemaTrailerAudio?: boolean;
    /** Stremio's Home rows in the order chosen in «Manage sections», and those switched off there. */
    cinemaSectionOrder?: string[];
    cinemaHiddenSections?: string[];
  }
}
