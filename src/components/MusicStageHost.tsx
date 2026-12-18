import { useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useMemo, useRef, useState } from "react";
import { closeMusicStage, localMusicPosition, readMusicLevels, startMusicAnalysis, useMusic } from "../music";
import { useAlbumArtwork, usePlayback } from "../nowPlaying";
import { useProviderVisualLevels } from "../musicVisualLevels";
import { readClock, syncClock, type PlaybackClock } from "../lyricsCore";
import { NowPlayingStage } from "./NowPlayingStage";

export function MusicStageHost() {
  const [provider] = useState(() => useMusic.getState().stageProvider);
  const active = useIsPresent();
  const reduced = useReducedMotion();
  const { title, artist, album, playing, control, localTrack, session, duration } = usePlayback(provider);
  const { cover } = useAlbumArtwork(localTrack, session, { provider: provider === "local" ? undefined : provider });
  const localPlaying = Boolean(localTrack && playing && active);
  const meter = session?.app === "Spotify Connect" ? "spotifyConnect"
    : session?.app === "YouTube Music" ? "youtubeMusic"
    : session && /spotify/i.test(session.app) ? "spotifyDesktop" : undefined;
  const readLevels = useProviderVisualLevels(meter, playing && active && !reduced);
  useEffect(() => {
    if (localPlaying) void startMusicAnalysis().catch(() => {});
  }, [localPlaying]);

  // Polled providers report a slightly old position about once a second; the clock
  // runs smoothly between polls and snaps on seeks, pauses and track changes.
  const clock = useRef<PlaybackClock>(undefined);
  const trackKey = localTrack ? `local:${localTrack.path}` : JSON.stringify([session?.app, title, artist, album]);
  const remotePosition = session && typeof session.elapsed === "number" ? session.elapsed : undefined;
  useEffect(() => {
    if (localTrack || remotePosition === undefined) { clock.current = undefined; return; }
    clock.current = syncClock(clock.current, { key: trackKey, position: remotePosition, playing, duration }, performance.now());
  }, [localTrack, trackKey, remotePosition, playing, duration]);

  const remoteClock = remotePosition !== undefined;
  const lyricsTrack = useMemo(() => title ? {
    title, artist: artist ?? "", album: album || undefined, path: localTrack?.path,
    duration: localTrack?.durationSeconds || duration || undefined,
  } : undefined, [title, artist, album, localTrack?.path, localTrack?.durationSeconds, duration]);
  const lyrics = useMemo(() => ({
    track: lyricsTrack,
    readPosition: localTrack ? localMusicPosition
      : remoteClock ? () => readClock(clock.current, performance.now()) : null,
  }), [lyricsTrack, localTrack, remoteClock]);

  return <NowPlayingStage
    active={active}
    title={title ?? ""}
    artist={artist}
    album={album}
    cover={cover}
    playing={playing}
    onToggle={() => { if (title) control("toggle"); }}
    onPrevious={() => { if (title) control("previous"); }}
    onNext={() => { if (title) control("next"); }}
    onClose={closeMusicStage}
    readLevels={localTrack ? readMusicLevels : readLevels}
    lyrics={lyrics}
  />;
}
