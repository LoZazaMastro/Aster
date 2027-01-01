import { convertFileSrc } from "@tauri-apps/api/core";
import { api, isTauri } from "./api";
import { mockGameFolders, previewAssociations } from "./mock";
import { steamLanguage } from "./i18n";
import type { Art, ArtChoices, ArtKind, Game } from "./types";
import { folderPreview, previewFolderRequest } from "./folderPreview";
import type { ArtworkKeyField, ArtworkOption, ArtworkPage, ArtworkProduct, ArtworkProvider, ExternalArtworkProvider } from "./artworkFilters";
import { useServiceLinks } from "./serviceLinks";
import { stremioMock } from "./stremioMockGate";
import { playbackReply } from "./spotifyConnect";
import { announceSpotifyPlaying, beginSpotifyReport, spotifyTrackStarting, withdrawSpotifyPlaying } from "./spotifyNowPlaying";

export async function invoke<T>(command: string, args: Record<string, unknown> = {}) {
  return (await import("@tauri-apps/api/core")).invoke<T>(command, args);
}

export const gameFolderAvailable = (game: Game) => isTauri
  ? invoke<boolean>("game_folder_available", { id: game.id }) : Promise.resolve(!!game.installDir && !game.site);

export type GameAudioLevel = { level: number; token: string };
export const gameAudioLevel = (id: string) => isTauri ? invoke<GameAudioLevel | null>("game_audio_level", { id }) : Promise.resolve(null);
export const setGameAudioLevel = (id: string, token: string, level: number) => invoke<GameAudioLevel>("set_game_audio_level", { id, token, level });

export const gameDualSenseDefault = (id: string) => isTauri
  ? invoke<boolean>("game_dualsense_default", { id })
  : Promise.resolve(false);

/** The game in progress sees the DualSense as an Xbox pad, or not, from now on. Nothing happens if it isn't running. */
export const gameDualSenseLive = (id: string, on: boolean) => isTauri
  ? invoke<void>("game_dualsense_live", { id, on })
  : Promise.resolve();

export const gameLaunchOptionsAvailable = (game: Game) => isTauri
  ? invoke<boolean>("game_launch_options_available", { id: game.id })
  : Promise.resolve(game.kind !== "app" && (game.source === "steam" || game.source === "custom"));

/** Whose launcher this game can start without: CD PROJEKT RED's, Larian's, or none. */
export const gameLauncherSkip = (id: string) => isTauri
  ? invoke<"red" | "larian" | null>("game_launcher_skip", { id })
  : Promise.resolve(null);

/** Arguments written in the shortcut a local game was added from. */
export const gameShortcutArguments = (id: string) => isTauri
  ? invoke<string | null>("game_shortcut_arguments", { id })
  : Promise.resolve(null);

// The dashboard and its nested Control Center share one native presentation.
let guide: { id: number; finished: boolean } | undefined;
let pendingGuideExit: { owner: typeof guide } | undefined;

export function trackGuidePresentation(requestId: number) {
  guide = { id: requestId, finished: false };
}

export function presentGuide(requestId: number) {
  trackGuidePresentation(requestId);
  return isTauri ? invoke<boolean>("guide_present", { requestId }) : Promise.resolve(false);
}

export async function restoreGuide(restoreForeground = true, requestId?: number, showMain = false) {
  const owner = guide;
  const restored = !isTauri || await invoke<boolean>("guide_restore", {
    restoreForeground,
    requestId,
    ...(showMain ? { showMain: true } : {}),
  });
  if (restored && owner && (requestId === undefined || owner.id === requestId)) owner.finished = true;
  return restored;
}

export function beginGuideExit() {
  // Home and the menu (Back, widget actions) share the same native return.
  // A new presentation is immediately actionable, even before an old IPC reply.
  const owner = guide;
  if (pendingGuideExit && pendingGuideExit.owner === owner) return;
  const pending = pendingGuideExit = { owner };
  const id = owner && !owner.finished ? owner.id : undefined;
  const current = () => guide === owner && pendingGuideExit === pending;
  return {
    current,
    finish: () => { if (pendingGuideExit === pending) pendingGuideExit = undefined; },
    restore: (foreground: boolean) => restoreGuide(foreground, id),
    // Never retry an unscoped command. Even if a new request has yet to reach
    // the WebView, the native thread checks this specific id before restoring.
    release: () => id !== undefined && current() ? restoreGuide(false, id).catch(() => false) : false,
  };
}

export type Track = {
  title: string; artist: string; path: string; album?: string; albumArtist?: string; cover?: string | null;
  year?: number | null; trackNumber?: number; discNumber?: number; durationSeconds?: number; bpm?: number | null;
  /** ReplayGain from the tags, in dB. */
  trackGain?: number; albumGain?: number;
  artistPortrait?: string | null; artistPortraitSource?: string | null; artistPortraits?: Record<string, string>; artistBackgrounds?: Record<string, string>; artistMbid?: string;
  /** Every credited artist ("A feat. B" → ["A", "B"]), one spelling per artist across the library. */
  artists?: string[];
  /** Album identity from the scanner: MusicBrainz release, album artist + title, or folder + title. */
  albumId?: string;
  /** Part of a compilation; `albumArtist` is then "Various Artists". */
  compilation?: boolean;
  genres?: string[];
  /** Year of this edition when it differs from the original `year` (reissue, remaster). */
  releaseYear?: number;
  discTotal?: number; discSubtitle?: string;
  albumMbid?: string; releaseGroupMbid?: string; albumArtistMbid?: string;
  /** The file has artwork inside its tags (the scanner extracts it into `cover`). */
  embeddedCover?: boolean;
};
export type MusicAlbumCover = { albumId: string; cover: string };
export type MusicArtistBio = { description: string; source: string; language: string };
export const getMusicAlbumAbout = (album: string, artist: string, language: string) => isTauri
  ? invoke<MusicArtistBio | null>("music_album_about", { album, artist, language }) : Promise.resolve(null);
export const getMusicArtistBio = (artist: string, language: string, mbid?: string) => isTauri
  ? invoke<MusicArtistBio | null>("music_artist_bio", { artist, language, mbid })
  : Promise.resolve(null);

export type MusicScanProgress = {
  scanId: string;
  phase: "files" | "tags" | "albums" | "library" | "portraits" | "portraitsWaiting" | "ready" | "partial";
  checked: number;
  total?: number | null;
  partial?: boolean;
  unavailable?: number;
};

export async function listenMusicScan(listener: (progress: MusicScanProgress) => void) {
  if (!isTauri) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  return listen<MusicScanProgress>("aster:music-scan-progress", ({ payload }) => listener(payload));
}

export const musicFile = (path: string) => isTauri ? invoke<Track>("music_file", { path }) : Promise.reject("Could not open this track");
/** Reads a folder's library as its last scan saved it. The folder is scanned only with `rescan` (a refresh
 *  the user asked for, a retry, the setup) or when it has no saved library yet (a folder just added). */
export const musicLibrary = (folder: string, enrichArtists = false, scanId?: string, retryMissing = false, rescan = false, missingOnly = false) => isTauri ? invoke<Track[]>("music_library", { folder, enrichArtists, scanId, retryMissing, rescan, missingOnly })
  : folderPreview ? previewFolderRequest<Track[]>("music", folder)
  // Sample library for the browser preview on mock data.
  : import.meta.env.DEV ? import("./mockMusic").then(({ mockMusicLibrary }) => mockMusicLibrary(folder)) : Promise.resolve([]);

/** Asked once the saved library is on screen: the folder is listed again and only new or changed files are
 *  read. The new library, or `null` when nothing changed (or the folder was already read in this session). */
export const checkMusicLibrary = (folder: string, scanId: string) => isTauri ? invoke<Track[] | null>("music_library_check", { folder, scanId })
  : Promise.resolve(null);

export const cancelMusicScan = (scanId: string) => isTauri ? invoke<boolean>("cancel_music_scan", { scanId }) : Promise.resolve(true);

export type LocalPlaylist = { id: string; title: string; paths: string[] };
export const musicPlaylists = (folder: string) => isTauri
  ? invoke<LocalPlaylist[]>("music_playlists", { folder }) : Promise.resolve([]);

export type YouTubeResult = { id: string; title: string; uploader?: string | null; duration?: number | null };
export const searchYouTubeAudio = (query: string) => invoke<YouTubeResult[]>("search_youtube_audio", { query });
/** `fresh`: the address given last time could not be played, so the kept one is not reused. */
export const resolveYouTubeAudio = (id: string, fresh = false) => invoke<{ id: string; title: string; url: string; loudness?: number | null }>("resolve_youtube_audio", { id, fresh });
/** For an address somebody is waiting to hear: a failure can suggest updating yt-dlp. */
export const reportYouTubeFailure = async (error: unknown): Promise<never> => (await import("./youtubeTool")).reportExtractorFailure(error);
/** The connection changed: the addresses found from the one before are not good any more. */
export const forgetYouTubeAddresses = () => isTauri ? invoke<void>("forget_youtube_addresses").catch(() => undefined) : Promise.resolve();
/** Gets the slow first steps of a YouTube preview going while a music panel is open. */
export const warmYouTubeAudio = () => isTauri ? invoke<void>("warm_youtube_audio").catch(() => undefined) : Promise.resolve();
export type ThemeDownloadProgress = { requestId: string; received: number; total: number | null; elapsedMs?: number; phase: "downloading" | "processing" | "saving" };
export async function onThemeDownloadProgress(cb: (progress: ThemeDownloadProgress) => void) {
  if (!isTauri) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  return listen<ThemeDownloadProgress>("aster:theme-download-progress", ({ payload }) => cb(payload));
}
export async function downloadYouTubeAudio(id: string, gameId: string, requestId: string = crypto.randomUUID(), signal?: AbortSignal) {
  signal?.throwIfAborted();
  let pending = true;
  const cancel = async () => {
    try {
      // The abort may arrive before the queued native command registers its ticket.
      while (pending && !await invoke<boolean>("cancel_youtube_audio", { requestId })) {
        await new Promise(resolve => window.setTimeout(resolve, 75));
      }
    } catch (error) { console.error(error); }
  };
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    const result = await invoke<{ path: string; folder: string; title: string }>("download_youtube_audio", { id, gameId, requestId });
    signal?.throwIfAborted();
    return result;
  } catch (error) {
    signal?.throwIfAborted();
    return (await import("./youtubeTool")).reportExtractorFailure(error);
  } finally {
    pending = false;
    signal?.removeEventListener("abort", cancel);
  }
}
export type GameThemeRemoval = {
  themes: Array<{ gameId: string; src: string }>;
  removedFiles: number;
  failedFiles: number;
};
export const removeGameThemeDownloads = (gameId?: string) =>
  invoke<GameThemeRemoval>("remove_game_theme_downloads", { gameId: gameId ?? null });
export type GameSoundbiteRemoval = {
  soundbites: Array<{ gameId: string; src: string }>;
  removedFiles: number;
  failedFiles: number;
};
export const removeGameSoundbiteDownloads = () => invoke<GameSoundbiteRemoval>("remove_game_soundbite_downloads");
export const saveCurtainBackground = (gameId: string, source: string) =>
  invoke<string>("save_curtain_background", { gameId, source });

export const musicCover = (path: string): Promise<string | null> =>
  isTauri ? invoke<string | null>("music_cover", { path }) : Promise.resolve(null);

export type MediaSession = {
  app: string; title: string; artist: string; playing: boolean; album?: string; cover?: string | null;
  elapsed?: number; duration?: number; uri?: string;
  /** Between two tracks, or loading the first: silent for a moment, not paused. */
  starting?: boolean;
};
type PlaybackProvider = "spotify" | "spotifyConnect" | "spotifyDesktop" | "youtubeMusic";

export function playbackProvider(media: MediaSession | null, provider?: "spotify"): PlaybackProvider | undefined {
  if (media?.app === "YouTube Music") return "youtubeMusic";
  if (media?.app === "Spotify Connect") return "spotifyConnect";
  return provider === "spotify" ? "spotifyDesktop" : undefined;
}

export async function mediaSession(action?: "toggle" | "next" | "previous" | "pause" | "play", includeCover = false, provider?: PlaybackProvider) {
  if (!isTauri) return null;
  // Connect treats a toggle during LoadingPlay as a pause. A second press on
  // Play should simply read the load already in progress, without restarting it.
  if (provider === "spotifyConnect" && (action === "toggle" || action === "play") && spotifyTrackStarting()) action = undefined;
  const args = { action: action ?? null, includeCover };
  const system = (scope?: "spotify") => invoke<MediaSession>("aster_media_session", { ...args, provider: scope });
  if (provider === "spotifyDesktop") return system("spotify");
  if (provider === "youtubeMusic" || !provider) {
    const readYouTube = () => invoke<Omit<MediaSession, "app"> | null>("youtube_music_player", {
      change: provider === "youtubeMusic" && action ? { action } : null,
    }).then(player => player && { ...player, app: "YouTube Music" });
    const youtube = await readYouTube().catch(() => null);
    if (provider === "youtubeMusic") return youtube;
    if (youtube?.playing) {
      if (action) return mediaSession(action, includeCover, "youtubeMusic");
      return youtube;
    }
    if (youtube?.starting && !action) return youtube;
  }
  if (!provider && action) return system();

  // Play and pause show on the press; a track chosen a moment ago shows at once. Both last
  // until Spotify Connect reports them.
  const toggling = provider === "spotifyConnect" && (action === "toggle" || action === "play" || action === "pause") ? action : undefined;
  const pending = toggling ? announceSpotifyPlaying(toggling) : undefined;
  const reconcile = beginSpotifyReport();
  const report = playbackReply(invoke<MediaSession | null>("spotify_connect_media", args), 6_000,
    action ? () => api.log("warn", "Spotify Connect: control reply timeout") : undefined);
  const receiver = reconcile(await report.catch((error) => {
    if (pending) withdrawSpotifyPlaying(pending);
    if (provider === "spotifyConnect" || error === "playback") throw error;
    return null;
  }));
  if (provider === "spotifyConnect") return receiver;
  if (provider === "spotify") return receiver ?? system("spotify");
  if (receiver?.playing || receiver?.starting) return receiver;

  const current = await system().catch((error) => {
    if (!receiver) throw error;
    return null;
  });
  return current?.title ? current : receiver;
}

export const reviewArtworkChoices = (reviewTitle: string, kind: ArtKind, savedOnly: boolean, filters?: object, query?: string, productId?: string, cursor?: string) =>
  invoke<ArtChoices>("art_choices", { id: "", reviewTitle, kind, savedOnly, filters, query, productId, cursor });
export const prepareReviewArtwork = (romPath: string, kind: ArtKind, src: string, importLink: boolean, forced = false) =>
  invoke<string>("prepare_review_artwork", { romPath, kind, src, importLink, forced });

export async function artworkProviderChoices(provider: ExternalArtworkProvider, kind: ArtKind, query: string,
  language: string, productId?: string, cursor?: string, platform?: string): Promise<ArtworkPage> {
  if (!isTauri) return { options: [] };
  // E75: the console was dropped here, so LaunchBox's first title match won whatever its platform.
  return invoke<ArtworkPage | ArtworkOption[]>("artwork_provider_choices", { provider, kind, query, language, productId, cursor, platform })
    .then((response) => Array.isArray(response) ? { options: response } : response);
}

export const officialSteamArtwork = (appId: number, language = steamLanguage()): Promise<Art> =>
  isTauri ? invoke<Art>("official_steam_artwork", { appId, language }) : Promise.resolve({ cover: [], hero: [], logo: [], icon: [] });

export const artworkProviderGames = (provider: ArtworkProvider, query: string, language: string, platform?: string) =>
  isTauri ? invoke<ArtworkProduct[]>("artwork_provider_games", { provider, query, language, platform }) : Promise.resolve([]);

export type CoverBatchVariant = "vertical" | "square" | "logo" | "hero" | "curtain";
export type CoverBatchProgress = {
  issues?: { title: string; provider?: string | null; reason: string }[];
  unavailableSources?: string[];
  variant: CoverBatchVariant; total: number; checked: number; updated: number; skipped: number; alreadyAvailable: number; protected: number; missing: number; failed: number;
  cancelled: boolean; resumable?: boolean; installedOnly?: boolean;
};
export const refreshCoverBatch = (variant: CoverBatchVariant, requestId: string, action: "inspect" | "start" | "resume" = "start", installedOnly?: boolean) =>
  invoke<CoverBatchProgress>("refresh_cover_batch", { variant, requestId, action, installedOnly });
export const cancelCoverBatch = (requestId: string) =>
  invoke<boolean>("cancel_cover_batch", { requestId });

export const setArtworkProviderKey = (provider: ExternalArtworkProvider, field: ArtworkKeyField, value: string) =>
  invoke<void>("set_artwork_provider_key", { provider, field, value });

export type AssociationSource = "steam" | "xbox" | "playstation" | "nintendo" | "gog" | "epic" | "ign" | "igdb" | "launchbox" | "wikipedia";
/** A corrected association. `id` is the Steam app id (0 for the other sources); `key` is the other
 *  source's id: Xbox product id, PlayStation concept or product id, Nintendo fs_id, GOG product id,
 *  Epic page slug, IGN slug, IGDB id, LaunchBox id, Wikipedia page id. */
export type GameAssociation = { source: AssociationSource; id: number; key?: string | null; title: string; year?: number | null };
export type EmulationMetadataHit = { id: number; title: string; year?: number | null; platform: string; covers: string[] };

export const searchEmulationMetadata = (platform: string, query: string) =>
  invoke<EmulationMetadataHit[]>("emulation_metadata_search", { platform, query });

/** The whole record of the catalog's game `databaseId`: its facts and its four pictures, ready to show. */
export const emulationAssociationMetadata = (platform: string, databaseId: number, region?: string | null) =>
  invoke<NonNullable<import("./emulationCatalog").EmulationRom["metadata"]>>("emulation_association_metadata", { platform, databaseId, region: region ?? null });

/** `platform` names the console of the record when it is not the game's own; the game keeps its emulator. */
export const setEmulatedGameAssociation = (id: string, databaseId: number | null, platform?: string) =>
  invoke<Game[]>("emulation_set_game_association", { id, databaseId, platform: platform ?? null });

export async function searchGameAssociations(query: string): Promise<GameAssociation[]> {
  if (isTauri) return invoke<GameAssociation[]>("search_game_associations", { query });
  const games = await api.getLibrary(false);
  return games.filter((game) => game.source === "steam" && game.name.toLowerCase().includes(query.toLowerCase()))
    .map((game): GameAssociation => ({ source: "steam", id: Number(game.sourceId), title: game.name })).filter((item) => item.id > 0);
}

export function gameAssociation(id: string): Promise<GameAssociation | null> {
  return isTauri ? invoke<GameAssociation | null>("get_game_association", { id }) : Promise.resolve(previewAssociations.get(id) ?? null);
}

export async function setGameAssociation(id: string, association: GameAssociation | null, deferArtwork?: boolean): Promise<Game[]> {
  if (isTauri) return invoke<Game[]>("set_game_association", { id, association, deferArtwork });
  if (association) previewAssociations.set(id, association);
  else previewAssociations.delete(id);
  return (await api.getLibrary(false)).map((game) => {
    const edition = previewAssociations.get(game.id);
    return edition ? { ...game, name: edition.title, ...(edition.source === "steam" ? { catalogEditionId: edition.id } : {}) } : game;
  });
}

export const saveGamingSplashLogo = (path: string) => invoke<string>("save_gaming_splash_logo", { path });

export type FolderGame = { path: string; name: string; recommended: boolean };
export type FolderScanIssue = "entryLimit" | "candidateLimit" | "unreadableEntries";
type FolderGameScan = { candidates: FolderGame[]; truncated: boolean; scanIssue?: FolderScanIssue };
export const scanGameFolder = (folder: string) => folderPreview && !isTauri
  ? previewFolderRequest<FolderGameScan>("games", folder) : invoke<FolderGameScan>("scan_game_folder", { folder });
export const importGameFolder = (folder: string, games: { path: string; name: string }[]) =>
  invoke<Game[]>("import_game_folder", { folder, games });

export type LinkedGameFolderExclusion = { path: string; kind: "file" | "directory" };
export type LinkedGameFolder = {
  id: string;
  path: string;
  gameCount: number;
  gameIds?: string[];
  status: "ready" | "offline" | "partial";
  scanIssue?: FolderScanIssue;
  lastSync?: number;
  exclusions: LinkedGameFolderExclusion[];
};

export const listLinkedGameFolders = () =>
  isTauri ? invoke<LinkedGameFolder[]>("list_linked_game_folders") : mockGameFolders.list();

/** One executable the folder review offers: `gameId` is its library id once the folder is linked;
 *  executables of one game share `group`. */
export type FolderPreviewGame = { gameId: string; path: string; name: string; group: string; recommended: boolean };
export type GameFolderPreview = { path: string; games: FolderPreviewGame[]; truncated: boolean; scanIssue?: FolderScanIssue };
/** What linking a folder would add, without linking it. */
export const previewGameFolder = async (path: string): Promise<GameFolderPreview> => {
  if (isTauri) return invoke<GameFolderPreview>("preview_linked_game_folder", { path });
  if (!folderPreview) return mockGameFolders.preview(path);
  const scan = await previewFolderRequest<FolderGameScan>("games", path);
  return { path, truncated: scan.truncated, scanIssue: scan.scanIssue, games: scan.candidates.map((game) => ({ ...game, gameId: "custom:preview:" + game.path,
    group: game.path.slice(path.length).split(/[\\/]/).filter(Boolean).slice(0, -1)[0]?.toLowerCase() ?? game.name.toLowerCase() })) };
};
/** Starts a folder's game from another executable in its folder, keeping the game (the same command
 *  as a local game's Change executable). */
export const setLinkedGameExecutable = (id: string, path: string) => isTauri
  ? invoke<Game[]>("set_custom_game_location", { id, path }) : mockGameFolders.setExecutable(id, path);
/** Links a folder keeping only the `include`d executables: the `exclude`d ones become file exceptions. */
export const applyGameFolder = (path: string, include: string[], exclude: string[]) => isTauri
  ? invoke<LinkedGameFolder[]>("apply_linked_game_folder", { path, include, exclude })
  : mockGameFolders.apply(path, include, exclude);
export const prepareLinkedGameArt = (entries: [string, string[]][], associations?: Record<string, GameAssociation | null>) => isTauri
  ? invoke<void>("prepare_linked_game_art", { entries, associations, language: steamLanguage() }) : Promise.resolve();
export const linkGameFolder = (path: string) =>
  invoke<LinkedGameFolder[]>("link_game_folder", { path });
export const syncLinkedGameFolders = (id?: string) =>
  invoke<LinkedGameFolder[]>("sync_linked_game_folders", { id });
export const unlinkGameFolder = (id: string) =>
  isTauri ? invoke<LinkedGameFolder[]>("unlink_game_folder", { id }) : mockGameFolders.unlink(id);
export const setLinkedGameFolderExclusion = (id: string, path: string, kind: LinkedGameFolderExclusion["kind"], excluded: boolean) =>
  invoke<LinkedGameFolder[]>("set_linked_game_folder_exclusion", { id, path, kind, excluded });

export type ExternalStore = "epic" | "gog" | "amazon" | "itch" | "battlenet" | "ea" | "ubisoft";
export const openEaLibrary = () => invoke<void>("open_ea_library");

/** "canceled": both copies changed and the player went back from the choice, so nothing was written. */
export type CloudSaveOutcome = "synced" | "unchanged" | "conflict" | "unavailable" | "busy" | "running" | "canceled";

export const cloudSavesAvailable = (id: string) => isTauri
  ? invoke<boolean>("cloud_saves_available", { id }) : Promise.resolve(false);

export const syncCloudSaves = (id: string) => invoke<CloudSaveOutcome>("sync_cloud_saves", { id });

export const linkStoreCatalog = (provider: ExternalStore, fromPlaynite = false) => invoke<ExternalStoreStatus>("link_store_catalog", { provider, fromPlaynite });
export type ExternalStoreStatus = { galaxyAvailable?: boolean; galaxyLinked?: boolean; available: boolean; connected: boolean; games: number;
  /** Ubisoft only: the account signed in to Aster for its own installs. */
  installAccount?: string };

export const amazonGamesClientAvailable = () => isTauri
  ? invoke<boolean>("amazon_games_client_available")
  : Promise.resolve(false);

export const openAmazonGamesClient = () => invoke<void>("open_amazon_games_client");

export const linkEpicLibrary = () => invoke<ExternalStoreStatus>("link_epic_library");

export const linkAmazonLibrary = () => invoke<ExternalStoreStatus>("link_amazon_library");

export const linkGogGalaxy = () => invoke<ExternalStoreStatus>("link_gog_galaxy");

export const linkUbisoftAccount = () => invoke<ExternalStoreStatus>("link_ubisoft_account");

export const ubisoftSignOut = () => invoke<ExternalStoreStatus>("ubisoft_sign_out");

export const externalStoreStatus = (provider: ExternalStore): Promise<ExternalStoreStatus> => isTauri
  ? invoke<ExternalStoreStatus>("external_store_status", { provider })
  : Promise.resolve({ available: false, connected: false, games: 0 });

export const beginExternalStoreLink = (provider: ExternalStore) =>
  invoke<{ url: string; requiresCode: boolean }>("external_store_begin", { provider });

export const finishExternalStoreLink = (provider: ExternalStore, code: string) =>
  invoke<ExternalStoreStatus>("external_store_finish", { provider, code });

export const syncExternalStore = (provider: ExternalStore) =>
  invoke<ExternalStoreStatus>("external_store_sync", { provider });

export const disconnectExternalStore = (provider: ExternalStore) =>
  invoke<void>("external_store_disconnect", { provider });

export type StremioTicket = { code: string; link: string; expiresAt: number };
export type StremioAddon = { id: string; name: string };
type StremioLinkStatus = "idle" | "pending" | "expired" | "linked";

let stremioRevision = 0;
export async function stremioStatus() {
  const revision = stremioRevision;
  const status = isTauri ? await invoke<{ linked: boolean; profile?: string }>("stremio_account_status")
    : stremioMock ? { linked: true, profile: "guest" } : null;
  const linked = status?.linked === true;
  if (revision === stremioRevision) useServiceLinks.setState({ stremio: linked, stremioProfile: status?.profile || "guest" });
  return { linked };
}
export const beginStremioLink = () => isTauri ? invoke<StremioTicket>("stremio_link_begin")
  : Promise.reject(new Error("Stremio account is available in Aster for Windows"));
export async function pollStremioLink() {
  const revision = stremioRevision;
  const status = await invoke<StremioLinkStatus>("stremio_link_poll");
  if (status === "linked" && revision === stremioRevision) {
    stremioRevision++;
    await stremioStatus();
  }
  return status;
}
export const cancelStremioLink = () => isTauri ? invoke<void>("stremio_link_cancel") : Promise.resolve();
export async function disconnectStremio() {
  const profile = useServiceLinks.getState().stremioProfile;
  await invoke<void>("stremio_account_logout");
  stremioRevision++;
  useServiceLinks.setState({ stremio: false, stremioProfile: "guest" });
  if (profile && profile !== "guest") {
    const { clearCinemaProfile } = await import("./cinemaState");
    clearCinemaProfile(profile);
  }
}
export const stremioAddons = () => isTauri ? invoke<StremioAddon[]>("stremio_account_addons")
  : stremioMock ? stremioMock.then((mock): StremioAddon[] => [{ id: mock.MOCK_TORRENTS, name: "Torrentio" }]) : Promise.resolve([]);
export type CinemaAccountItem = { id: string; type: string; name: string; poster?: string };
export type CinemaAccountEntry = CinemaAccountItem & { saved: boolean; videoId?: string; position?: number; duration?: number; lastWatched?: string; timesWatched?: number };

export const cinemaAccountLibrary = () => isTauri
  ? invoke<CinemaAccountEntry[]>("cinema_account_library") : Promise.resolve([]);
export const cinemaAccountLibrarySet = (item: CinemaAccountItem, saved: boolean) =>
  invoke<void>("cinema_account_library_set", {
    item: { id: item.id, type: item.type, name: item.name, poster: item.poster }, saved, at: new Date().toISOString(),
  });

export const cinemaAccountProgress = (item: CinemaAccountItem, position: number, duration: number, videoId?: string) =>
  invoke<void>("cinema_account_progress", {
    item: { id: item.id, type: item.type, name: item.name, poster: item.poster },
    progress: { position, duration, videoId }, at: new Date().toISOString(),
  });

export const cinemaTorrentMediaUrl = (jobId: string) => {
  if (!isTauri || !/^[a-z\d_-]{1,96}$/i.test(jobId)) return null;
  return convertFileSrc(jobId, "cinema-media");
};

export const stremioResource = <T>(addonId: string, resource: "manifest" | "catalog" | "meta" | "stream" | "subtitles",
  mediaType?: string, mediaId?: string, extra?: string) =>
  invoke<T>("stremio_account_resource", { addonId, resource, mediaType, mediaId, extra });

async function publicResponse(url: string) {
  const response = await fetch(url, { signal: AbortSignal.timeout(12000), credentials: "omit" });
  if (!response.ok) throw new Error(String(response.status));
  return response;
}

export async function publicText(url: string) {
  if (isTauri) return invoke<string>("aster_public_data", { url });
  return (await publicResponse(url)).text();
}

export async function publicDocument(url: string) {
  if (isTauri) return invoke<{ url: string; text: string }>("aster_public_document", { url });
  const response = await publicResponse(url);
  return { url: response.url, text: await response.text() };
}

export async function publicJson<T>(url: string): Promise<T> {
  return JSON.parse(await publicText(url)) as T;
}

export type Weather = {
  place: string;
  unit: string;
  zone: string;
  retrievedAt?: number;
  windUnit?: string;
  precipitationUnit?: string;
  pressureUnit?: string;
  visibilityUnit?: string;
  current: { time: string; temperature_2m: number; apparent_temperature: number; weather_code: number;
    relative_humidity_2m?: number | null; wind_speed_10m?: number | null; wind_gusts_10m?: number | null;
    wind_direction_10m?: number | null; precipitation?: number | null; pressure_msl?: number | null;
    visibility?: number | null; is_day?: number | null };
  hourly: { time: string[]; temperature_2m: number[]; weather_code: number[]; precipitation_probability: number[]; is_day?: (number | null)[] };
  daily: { time: string[]; temperature_2m_max: number[]; temperature_2m_min: number[]; weather_code: number[];
    precipitation_probability_max?: (number | null)[]; sunrise?: (string | null)[]; sunset?: (string | null)[];
    uv_index_max?: (number | null)[] };
};

const sampleHours = Array.from({ length: 25 }, (_, index) =>
  new Date(Date.UTC(2026, 10, 25, 12 + index)).toISOString().slice(0, 16));
const sampleDays = Array.from({ length: 5 }, (_, index) => `2026-11-${25 + index}`);

export const weather = (city: string, language: string, imperial: boolean) =>
  isTauri ? invoke<Weather>("aster_weather", { city, language, imperial }) : Promise.resolve<Weather>({
    place: city, unit: imperial ? "°F" : "°C", zone: "Europe/Rome", windUnit: imperial ? "mph" : "km/h", retrievedAt: Date.now() / 1000,
    precipitationUnit: imperial ? "in" : "mm", pressureUnit: "hPa", visibilityUnit: imperial ? "ft" : "m",
    current: { time: "2026-11-25T12:00", temperature_2m: imperial ? 52 : 11, apparent_temperature: imperial ? 49 : 9, weather_code: 2,
      wind_speed_10m: imperial ? 6 : 10, wind_gusts_10m: imperial ? 12 : 19, wind_direction_10m: 235,
      precipitation: 0, pressure_msl: 1018, visibility: imperial ? 50_853 : 15_500, relative_humidity_2m: 71, is_day: 1 },
    hourly: { time: sampleHours, temperature_2m: sampleHours.map((_, i) => (imperial ? 50 : 10) + Math.round(3 * Math.sin(i / 3))),
      weather_code: sampleHours.map((_, i) => i >= 12 && i <= 16 ? 61 : i < 5 ? 2 : 3),
      precipitation_probability: sampleHours.map((_, i) => (i >= 10 && i <= 18 ? 60 - Math.abs(i - 14) * 12 : 5)),
      is_day: sampleHours.map((_, i) => i < 6 || i >= 20 ? 1 : 0) },
    daily: { time: sampleDays, temperature_2m_min: [5, 7, 6, 9, 7].map((c) => imperial ? Math.round(c * 1.8 + 32) : c),
      temperature_2m_max: [13, 15, 15, 16, 13].map((c) => imperial ? Math.round(c * 1.8 + 32) : c), weather_code: [2, 3, 2, 61, 0],
      precipitation_probability_max: [10, 15, 10, 74, 0], sunrise: sampleDays.map((day) => day + "T07:34"),
      sunset: sampleDays.map((day) => day + "T16:44"), uv_index_max: [1.5, 1.2, 1.4, 0.9, 1.7] },
  });
