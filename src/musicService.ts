import { useCallback, useEffect, useRef, useState } from "react";
import { mediaSession } from "./asterApi";
import { t } from "./i18n";
import { openSpotifyStage, openYouTubeMusicStage } from "./music";
import { useServiceLinks } from "./serviceLinks";
import { loadSpotifyPage, rememberedSpotifyPage, requestArtistHeaders, requestCardArt, spotifyCardPictures, type CardArt, type SpotifyArtistRef, type SpotifyPage, type SpotifyRequest } from "./spotifyCatalog";
import { authorizeSpotifyPlayback, playSpotifySelection, spotifyConnectStatus, spotifyPlaybackMessage, spotifyProfileStatus, spotifyWebStatus, type SpotifyRecentTrack } from "./spotifyConnect";
import { lastSpotifySession, onSpotifyMediaChanged, onSpotifyTrackAnnounced } from "./spotifyNowPlaying";
import { youtubeMusicPlayer, youtubeMusicStatus } from "./youtubeMusic";
import { loadYouTubePage, playYouTubeSelection, rememberedYouTubePage, requestYouTubeArtistHeaders, requestYouTubeCardArt, retryYouTubePage, youtubeCardPictures } from "./youtubeMusicCatalog";

/** What the tab of a music service needs from it. Spotify and YouTube Music are drawn by the same tab. */
export type MusicService = {
  id: "spotify" | "youtubeMusic";
  name: string;
  searchLabel: string;
  loadError: string;
  /** Whether the catalogue can be browsed, and how. */
  useLinks(): { canBrowse: boolean; webCatalog: boolean; webLinked: boolean };
  /** `hasTrack`: the full-screen player has something to show. `connected`: the player answers.
      `checked`: the connection has been read once. `started`: a track was just started from the tab. */
  usePresence(active: boolean): { hasTrack: boolean; connected: boolean; checked: boolean; started(): void };
  play(queue: SpotifyRecentTrack[], selected: SpotifyRecentTrack, canBrowse: boolean, shuffle?: boolean): Promise<void>;
  playbackMessage(error: unknown): string;
  openStage(): void;
  loadPage(request: SpotifyRequest, isLive?: () => boolean, onProgress?: (page: SpotifyPage) => void): Promise<SpotifyPage>;
  rememberedPage(key: string): SpotifyPage | undefined;
  /** The pictures a card has besides its cover, or `undefined` while they are not known yet. */
  cardPictures(key: string): CardArt | undefined;
  requestCardArt(cards: { kind: string; id: string }[]): void;
  requestArtistHeaders(artists: SpotifyArtistRef[]): void;
  /** Offered when the player answers but the catalogue is not linked. */
  connect?: { label: string; failed: string; run(): Promise<void> };
  /** Run before a page that failed is read again. */
  retry?(): Promise<void>;
};

function useSpotifyPresence(active: boolean) {
  // The browsing view only needs to know whether the full-screen player can open.
  const [hasTrack, setHasTrack] = useState(() => !!lastSpotifySession()?.title);
  const [checked, setChecked] = useState(false);
  const [connected, setConnected] = useState(false);
  const version = useRef(0);
  useEffect(() => onSpotifyTrackAnnounced(() => { version.current++; setHasTrack(true); }), []);
  useEffect(() => {
    if (!active) return;
    let live = true;
    let timer: number | undefined;
    const refresh = async () => {
      try {
        if (document.hidden) return;
        const [status] = await Promise.all([spotifyConnectStatus(), spotifyProfileStatus().catch(() => null), spotifyWebStatus()]);
        if (live) setChecked(true);
        if (!live || !status) return;
        const ready = status.state === "connected";
        setConnected(ready);
        if (!ready) {
          setHasTrack(false);
          return;
        }
        const started = version.current;
        const result = await mediaSession(undefined, false, "spotifyConnect").catch(() => null);
        if (live && started === version.current) setHasTrack(!!result?.title);
      } finally {
        if (live) timer = window.setTimeout(refresh, 4000);
      }
    };
    void refresh();
    // A track change reaches the page at once: only the player's own state is read again.
    const stop = onSpotifyMediaChanged(() => {
      const started = version.current;
      void mediaSession(undefined, false, "spotifyConnect").catch(() => null).then((result) => {
        if (live && started === version.current && result?.title) setHasTrack(true);
      });
    });
    return () => { live = false; window.clearTimeout(timer); stop(); };
  }, [active]);
  const started = useCallback(() => setConnected(true), []);
  return { hasTrack, connected, checked, started };
}

export const spotifyService: MusicService = {
  id: "spotify",
  name: "Spotify",
  searchLabel: "Search Spotify",
  loadError: "Could not load Spotify",
  useLinks() {
    const profileLinked = useServiceLinks(state => state.spotifyProfile);
    const webLinked = useServiceLinks(state => state.spotifyWeb);
    return { canBrowse: profileLinked || webLinked, webCatalog: webLinked && !profileLinked, webLinked };
  },
  usePresence: useSpotifyPresence,
  play: (queue, selected, canBrowse, shuffle) => playSpotifySelection(queue, selected, canBrowse, shuffle),
  playbackMessage: spotifyPlaybackMessage,
  openStage: openSpotifyStage,
  loadPage: loadSpotifyPage,
  rememberedPage: rememberedSpotifyPage,
  cardPictures: spotifyCardPictures,
  requestCardArt,
  requestArtistHeaders,
  connect: { label: "Connect your Spotify library", failed: "Could not connect Spotify", run: authorizeSpotifyPlayback },
};

function useYouTubePresence(active: boolean) {
  const [hasTrack, setHasTrack] = useState(false);
  const [checked, setChecked] = useState(false);
  useEffect(() => {
    if (!active) return;
    let live = true;
    let timer: number | undefined;
    const refresh = async () => {
      try {
        if (document.hidden) return;
        const [player] = await Promise.all([youtubeMusicPlayer().catch(() => null), youtubeMusicStatus().catch(() => null)]);
        if (!live) return;
        setChecked(true);
        setHasTrack(!!player?.title);
      } finally {
        if (live) timer = window.setTimeout(refresh, 4000);
      }
    };
    void refresh();
    return () => { live = false; window.clearTimeout(timer); };
  }, [active]);
  const started = useCallback(() => setHasTrack(true), []);
  // The player is Aster's own: there is nothing to pair, only the account to sign in to.
  return { hasTrack, connected: false, checked, started };
}

export const youtubeMusicService: MusicService = {
  id: "youtubeMusic",
  name: "YouTube Music",
  searchLabel: "Search YouTube Music",
  loadError: "Could not load YouTube Music",
  useLinks() {
    const canBrowse = useServiceLinks(state => state.youtubeMusic);
    return { canBrowse, webCatalog: false, webLinked: false };
  },
  usePresence: useYouTubePresence,
  play: playYouTubeSelection,
  playbackMessage: () => t("Could not open YouTube Music"),
  openStage: openYouTubeMusicStage,
  loadPage: loadYouTubePage,
  rememberedPage: rememberedYouTubePage,
  cardPictures: youtubeCardPictures,
  requestCardArt: requestYouTubeCardArt,
  requestArtistHeaders: requestYouTubeArtistHeaders,
  retry: retryYouTubePage,
};
