import { useEffect, useState } from "react";
import { mediaSession, musicCover, playbackProvider, type MediaSession, type Track } from "./asterApi";
import { t } from "./i18n";
import { skipTrack, toggleTrack, useMusic } from "./music";
import { toast } from "./store";
import { accentForImage } from "./util";
import { youtubeMusicPlayer } from "./youtubeMusic";
import type { MusicTransport } from "./musicPlayer";
import { onSpotifyPlayingAnnounced, onSpotifyTrackAnnounced } from "./spotifyNowPlaying";

async function readYouTubePlayback(action?: MusicTransport): Promise<MediaSession | null> {
  const player = await youtubeMusicPlayer(action ? { action } : undefined);
  if (!player?.title.trim()) return null;
  return { ...player, app: "YouTube Music", album: player.album ?? undefined };
}

function externalSession(media: MediaSession | null): MediaSession | null {
  if (!media?.title.trim() || /\baster\b|webview[.\s_-]*2/i.test(media.app)) return null;
  if (!media.artist && media.title.trim().toLowerCase() === document.title.trim().toLowerCase()) return null;
  return media;
}

export function usePlayback(provider?: "local" | "spotify" | "youtubeMusic", enabled = true, refreshKey = 0) {
  const track = useMusic((s) => s.queue[s.index]);
  const playing = useMusic((s) => s.playing);
  const duration = useMusic((s) => s.duration);
  const elapsed = useMusic((s) => s.elapsed);
  const [current, setCurrent] = useState<{ provider?: "spotify" | "youtubeMusic"; media: MediaSession | null }>();
  const media = current?.provider === provider ? current?.media ?? null : null;
  // A Spotify track chosen in Aster shows at once, before Spotify reports it.
  useEffect(() => provider === "spotify" && enabled
    ? onSpotifyTrackAnnounced((session) => setCurrent({ provider: "spotify", media: session })) : undefined, [provider, enabled]);
  useEffect(() => provider === "spotify" && enabled
    ? onSpotifyPlayingAnnounced((playing) => setCurrent((old) => old?.provider === "spotify" && old.media ? { ...old, media: { ...old.media, playing } } : old))
    : undefined, [provider, enabled]);
  useEffect(() => {
    if (provider === "local" || !enabled) return;
    let active = true;
    let reading = false;
    const update = async () => {
      if (document.hidden || reading) return;
      reading = true;
      try {
        const value = provider === "youtubeMusic" ? await readYouTubePlayback()
          : await mediaSession(undefined, false, provider === "spotify" ? "spotifyConnect" : undefined);
        if (active) setCurrent({ provider, media: externalSession(value) });
      } catch {
        // Keep the last known playback state during a transient provider error.
      } finally {
        reading = false;
      }
    };
    void update();
    const timer = setInterval(update, provider === "spotify" ? 1000 : provider === "youtubeMusic" ? 1800 : 4000);
    return () => { active = false; clearInterval(timer); };
  }, [provider, enabled, refreshKey]);
  const useLocal = !!track && (provider === "local" || (!provider && (playing || !media?.playing)));
  const control = (action: "toggle" | "next" | "previous") => {
    if (useLocal) {
      if (action === "toggle") toggleTrack();
      else skipTrack(action === "next" ? 1 : -1);
    } else if (media && provider !== "local") {
      const pending = provider === "youtubeMusic" ? readYouTubePlayback(action)
        : mediaSession(action, false, playbackProvider(media, provider));
      void pending.then((value) => setCurrent({ provider, media: externalSession(value) }))
        .catch(() => toast(t("Playback control is unavailable"), "warn"));
    }
  };
  return {
    title: useLocal ? track.title : media?.title,
    artist: useLocal ? track.artist : media?.artist,
    album: useLocal ? track.album : media?.album,
    playing: useLocal ? playing : !!media?.playing,
    duration: useLocal ? duration : media?.duration ?? 0,
    elapsed: useLocal ? elapsed : media?.elapsed ?? 0,
    localTrack: useLocal ? track : undefined,
    session: useLocal ? null : media,
    control,
  };
}

const coverRequests = new Map<string, { until: number; art: Promise<string | null> }>();

function coverRequest(key: string, load: () => Promise<string | null>) {
  const existing = coverRequests.get(key);
  if (existing && existing.until > Date.now()) return existing.art;
  const record = { until: Infinity, art: load().catch(() => null) };
  void record.art.then((value) => { if (!value) record.until = Date.now() + 8_000; });
  coverRequests.set(key, record);
  if (coverRequests.size > 8) {
    const oldest = coverRequests.keys().next().value;
    if (oldest) coverRequests.delete(oldest);
  }
  return record.art;
}

export function requestLocalTrackCover(path: string) {
  return coverRequest(`local:${path}`, () => musicCover(path));
}

export function mediaTrackKey(session: MediaSession) {
  return session.uri ? JSON.stringify([session.app, session.uri])
    : JSON.stringify([session.app, session.title, session.artist, session.album]);
}

/** Covers and tints already worked out, so a player that appears shows them on its first frame. */
const knownCovers = new Map<string, string | null>();
const knownTints = new Map<string, string | null>();
function remember<T>(map: Map<string, T>, key: string, value: T) {
  map.set(key, value);
  if (map.size > 64) map.delete(map.keys().next().value!);
}

export function useAlbumArtwork(track: Track | undefined, session: MediaSession | null,
  { provider, tint = false }: { provider?: "spotify" | "youtubeMusic"; tint?: boolean } = {}) {
  const localPath = track?.path;
  const key = localPath ? `local:${localPath}` : session?.title ? mediaTrackKey(session) : null;
  const provided = track?.cover ?? session?.cover;
  const [resolved, setResolved] = useState<{ key: string; cover: string | null }>();
  useEffect(() => {
    if (!key || provided || provider === "youtubeMusic") return;
    let active = true;
    const request = localPath ? requestLocalTrackCover(localPath) : coverRequest(key, async () => {
      const current = await mediaSession(undefined, true, playbackProvider(session, provider));
      return current && mediaTrackKey(current) === key ? current.cover ?? null : null;
    });
    void request.then((cover) => { if (cover) remember(knownCovers, key, cover); if (active) setResolved({ key, cover }); });
    return () => { active = false; };
  }, [key, localPath, provided, provider, session]);
  const cover = provided ?? (resolved?.key === key ? resolved.cover : key ? knownCovers.get(key) ?? null : null);
  const [sample, setSample] = useState<{ cover: string; color: string | null }>();
  useEffect(() => {
    if (!tint || !cover || knownTints.has(cover)) return;
    let active = true;
    void accentForImage(cover, true).then((color) => { remember(knownTints, cover, color); if (active) setSample({ cover, color }); }, () => {
      if (active) setSample({ cover, color: null });
    });
    return () => { active = false; };
  }, [cover, tint]);
  const known = !!cover && knownTints.has(cover);
  const color = !tint ? null : sample?.cover === cover ? sample?.color : known ? knownTints.get(cover!) ?? null : null;
  // Whether the cover is known, or known to be missing: until then a page waits for it.
  const coverSettled = !key || !!provided || resolved?.key === key || (!!key && knownCovers.has(key)) || provider === "youtubeMusic";
  return { cover, coverSettled, tint: color, tintReady: tint && !!cover && (sample?.cover === cover || known) };
}

