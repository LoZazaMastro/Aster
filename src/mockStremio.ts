// Sample Stremio for `npm run dev` (see stremioMockGate.ts). Titles, pictures and episodes are a snapshot
// of Cinemeta's public catalog (mockStremio.json), so the artwork URLs are the real metahub routes; sources
// and downloads are invented. Yellowjackets has three full seasons (10, 9 and 10 episodes).
import data from "./mockStremio.json";
import type { CinemaDownload, CinemaDownloadRequest } from "./cinemaState";
import type { Manifest, Meta, Stream } from "./stremio";

export const MOCK_TORRENTS = "https://mock.torrents.invalid/manifest.json";
const slow = localStorage.getItem("aster.mockStremio") === "slow";
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const metas = data.metas as Record<string, Meta>;
const catalogs = data.catalogs as Record<string, Meta[]>;

// An invented long-running series, the test case for the season row: 38 seasons and the specials
// (39 tabs), each with a different number of episodes (3 to 25), no pictures.
const longRun: Meta = {
  id: "mock-long-run", type: "series", name: "The Long Run", releaseInfo: "1989–", year: "1989–", runtime: "22 min", imdbRating: "8.7",
  description: "An invented series with thirty-eight seasons and a shelf of specials, here to try the season row.",
  genres: ["Animation", "Comedy"],
  videos: Array.from({ length: 39 }, (_, season) => Array.from({ length: season ? 3 + (season * 7) % 23 : 6 }, (_, index) => ({
    id: `mock-long-run:${season}:${index + 1}`, name: season ? `Episode ${index + 1} of season ${season}` : `Special ${index + 1}`,
    season, episode: index + 1, number: index + 1, released: new Date(Date.UTC(1989 + season, 8, 1 + index * 7)).toISOString(),
    overview: "A day like any other in a town that never changes.",
  }))).flat(),
};
metas[longRun.id] = longRun;
catalogs.series = [...catalogs.series, { ...longRun, videos: undefined }];

const cinemeta: Manifest = {
  id: "com.linvo.cinemeta", name: "Cinemeta", types: ["movie", "series"], resources: ["catalog", "meta"],
  // Cinemeta's catalogs, listed out of order on purpose: Home must still show them in its own order.
  catalogs: [
    { type: "series", id: "imdbRating", name: "Featured", extra: [{ name: "skip" }] },
    { type: "movie", id: "year", name: "New", extra: [{ name: "genre", isRequired: true, options: ["2026", "2025", "2024"] }, { name: "skip" }] },
    { type: "movie", id: "imdbRating", name: "Featured", extra: [{ name: "skip" }] },
    { type: "series", id: "top", name: "Popular", extra: [{ name: "search" }, { name: "skip" }] },
    { type: "series", id: "year", name: "New", extra: [{ name: "genre", isRequired: true, options: ["2026", "2025", "2024"] }, { name: "skip" }] },
    { type: "movie", id: "top", name: "Popular", extra: [{ name: "search" }, { name: "skip" }] },
  ],
};
// An account add-on with its own collection: listed before Cinemeta, shown after Cinemeta's rows.
const torrents: Manifest = {
  id: "mock.torrents", name: "Torrentio", types: ["movie", "series"], catalogs: [{ type: "movie", id: "collection", name: "Netflix" }],
  resources: [{ name: "stream", types: ["movie", "series"], idPrefixes: ["tt"] }],
};

const hash = (seed: string) => Array.from({ length: 40 }, (_, i) => "0123456789abcdef"[(seed.charCodeAt(i % seed.length) * (i + 7)) % 16]).join("");
function streams(id: string): Stream[] {
  const title = metas[id.split(":")[0]]?.name ?? "Title";
  return [["4k HDR", "2160p HDR · ENG ITA", "👤 6031 💾 27.1 GB"], ["4k DV", "2160p DV · ENG ITA", "👤 1424 💾 15.3 GB"],
    ["1080p", "1080p WEB-DL · ENG ITA", "👤 812 💾 4.2 GB"], ["720p", "720p WEB-DL · ENG", "👤 96 💾 1.9 GB"]]
    .map(([name, quality, size], index) => ({
      name: `Torrentio\n${name}`, title: `${title} ${quality}\n${size}`, infoHash: hash(id + index), fileIdx: 0,
    }));
}

export async function mockStremioManifest(url: string): Promise<Manifest> {
  if (slow) await sleep(700);
  if (url === MOCK_TORRENTS) return torrents;
  return cinemeta;
}

export async function mockStremioResource<T>(url: string, resource: string, type: string, id: string, extra?: string): Promise<T> {
  if (slow) await sleep(900);
  if (resource === "stream") return { streams: url === MOCK_TORRENTS ? streams(id) : [] } as T;
  if (resource === "catalog" && url === MOCK_TORRENTS && id !== "collection") return { metas: [] } as T;
  if (resource === "subtitles") return { subtitles: [] } as T;
  if (resource === "meta") return { meta: metas[id] } as T;
  const params = new URLSearchParams(extra);
  if (params.get("skip")) return { metas: [] } as T;
  const search = params.get("search")?.toLowerCase();
  let list = catalogs[type] ?? [];
  if (search) list = list.filter((meta) => meta.name.toLowerCase().includes(search));
  if (id === "imdbRating") list = [...list].sort((a, b) => Number(b.imdbRating ?? 0) - Number(a.imdbRating ?? 0));
  if (id === "year") list = list.filter((meta) => String(meta.releaseInfo ?? "").startsWith(params.get("genre") ?? ""));
  if (id === "collection") list = [...list].reverse().slice(0, 12);
  return { metas: list } as T;
}

const media = (id: string, episode?: { season: number; episode: number }) => {
  const meta = metas[id];
  const video = episode && meta.videos?.find((entry) => entry.season === episode.season && entry.episode === episode.episode);
  return {
    type: meta.type, title: meta.name, poster: meta.poster, background: meta.background, logo: meta.logo,
    releaseInfo: meta.releaseInfo, season: episode?.season, episode: episode?.episode,
    episodeTitle: video?.name, thumbnail: video?.thumbnail,
  };
};
let jobs: CinemaDownload[] = [
  { id: "odyssey", title: "The Odyssey", folder: "D:\\Stremio", status: "complete", received: 6.1e9, total: 6.1e9, mediaId: "tt33764258", videoId: "tt33764258", media: media("tt33764258") },
  { id: "hunger", title: "The Hunger Games", folder: "D:\\Stremio", status: "complete", received: 3.2e9, total: 3.2e9, mediaId: "tt1392170", videoId: "tt1392170", media: media("tt1392170") },
  ...[1, 2, 3].map((episode): CinemaDownload => ({ id: `yj-1-${episode}`, title: "Yellowjackets", folder: "D:\\Stremio", status: "complete",
    received: 1.4e9, total: 1.4e9, mediaId: "tt11041332", videoId: `tt11041332:1:${episode}`, media: media("tt11041332", { season: 1, episode }) })),
  ...[1, 2].map((episode): CinemaDownload => ({ id: `yj-2-${episode}`, title: "Yellowjackets", folder: "D:\\Stremio", status: "complete",
    received: 1.3e9, total: 1.3e9, mediaId: "tt11041332", videoId: `tt11041332:2:${episode}`, media: media("tt11041332", { season: 2, episode }) })),
  { id: "spider", title: "Spider-Man: Brand New Day", folder: "D:\\Stremio", status: "downloading", received: 2.4e9, total: 7.8e9, speed: 6.2e6,
    streamable: true, peers: { connected: 38, seeders: 212, uploaded: 1.1e8 }, mediaId: "tt22084616", videoId: "tt22084616", media: media("tt22084616") },
  { id: "oak", title: "The End of Oak Street", folder: "D:\\Stremio", status: "paused", received: 1.1e9, total: 4.4e9, mediaId: "tt27165187", videoId: "tt27165187", media: media("tt27165187") },
];

export async function mockCinemaInvoke<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  if (command === "cinema_torrent_jobs") return structuredClone(jobs) as T;
  if (command === "cinema_torrent_telemetry") return (jobs.find((job) => job.id === args.id) ?? null) as T;
  if (command === "cinema_torrent_action") {
    const { id, action } = args as { id: string; action: string };
    if (action === "cancel") jobs = jobs.filter((job) => job.id !== id || job.transient || job.status === "complete" || job.status === "error");
    else if (action === "delete" || action === "remove") jobs = jobs.filter((job) => job.id !== id);
    else jobs = jobs.map((job) => job.id === id ? { ...job, status: action === "pause" ? "paused" : "downloading" } : job);
    return undefined as T;
  }
  if (command === "cinema_torrent_enqueue") {
    const request = args.request as CinemaDownloadRequest;
    const job: CinemaDownload = { id: `mock-${Date.now()}`, title: request.title, folder: request.folder ?? "D:\\Stremio", status: "queued",
      received: 0, total: 3e9, mediaId: request.mediaId, videoId: request.videoId, media: request.media, transient: request.transient };
    jobs = [...jobs, job];
    return job as T;
  }
  if (command === "cinema_torrent_relocate") return String(args.folder) as T;
  throw new Error(`mockStremio: ${command}`);
}
