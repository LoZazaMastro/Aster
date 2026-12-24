import { sliderJump } from "../rightStick";
import { sliderSound } from "../sound";
import { useEffect, useRef, useState } from "react";
import type { MediaSession } from "../asterApi";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { observeRemoteVolume, nextMusicRepeat, type MusicOptions, type MusicQueueSnapshot, type MusicTransport } from "../musicPlayer";
import { mediaTrackKey, useAlbumArtwork } from "../nowPlaying";
import { spotifyConnectPlayer, spotifyConnectQueue } from "../spotifyConnect";
import { toast } from "../store";
import { youtubeMusicPlayer, youtubeMusicQueue } from "../youtubeMusic";
import { useHints } from "./Hints";
import { MusicPlayerSurface, type MusicPlayerFocusProps } from "./MusicPlayerSurface";
import { MusicQueueDialog } from "./MusicQueueDialog";

type Provider = "spotify" | "youtubeMusic";
type PlayerOptions = MusicOptions & { canShuffle?: boolean; canRepeat?: boolean };

const playerApis = {
  spotify: { options: spotifyConnectPlayer, queue: spotifyConnectQueue, name: "Spotify" },
  youtubeMusic: { options: youtubeMusicPlayer, queue: youtubeMusicQueue, name: "YouTube Music" },
};

function youtubeOptions(session: MediaSession | null) {
  const snapshot = session as (MediaSession & Partial<PlayerOptions>) | null;
  return snapshot && typeof snapshot.volume === "number" && typeof snapshot.shuffle === "boolean" && snapshot.repeat
    ? snapshot as PlayerOptions : undefined;
}

function usePlayerOptions(provider: Provider, active: boolean, hasTrack: boolean, observed?: PlayerOptions) {
  const [options, setOptions] = useState<PlayerOptions | null>(null);
  const revision = useRef(0);
  const saving = useRef(false);
  const pending = useRef<Partial<MusicOptions>>({});
  const read = playerApis[provider].options;
  const hasObservedOptions = !!observed;

  useEffect(() => observeRemoteVolume((source, volume) => {
    if (source === provider) {
      revision.current++;
      setOptions(current => current && { ...current, volume });
    }
  }), [provider]);

  useEffect(() => {
    if (observed && !saving.current) setOptions(observed);
  }, [observed]);

  useEffect(() => {
    if (!active || !hasTrack || hasObservedOptions) return;
    let present = true;
    const refresh = () => {
      if (saving.current) return;
      const version = revision.current;
      void read().then((next) => {
        if (present && version === revision.current) setOptions(next);
      }, () => {});
    };
    refresh();
    const timer = window.setInterval(refresh, 1500);
    return () => { present = false; window.clearInterval(timer); };
  }, [active, hasTrack, hasObservedOptions, read]);

  function update(change: Partial<MusicOptions>) {
    Object.assign(pending.current, change);
    revision.current++;
    setOptions((current) => current && { ...current, ...change });
    if (saving.current) return;
    saving.current = true;
    void (async () => {
      try {
        while (Object.keys(pending.current).length) {
          const change = pending.current;
          pending.current = {};
          try {
            const next = await read(change);
            if (!next) throw new Error("Playback control is unavailable");
            setOptions({ ...next, ...pending.current });
          } catch {
            const current = await read().catch(() => null);
            setOptions(current ? { ...current, ...pending.current } : null);
            toast(t("Playback control is unavailable"), "warn");
          }
        }
      } finally { saving.current = false; }
    })();
  }

  return { options: hasTrack ? options : null, update };
}

/** The player's position between two readings: the bar moves every half second instead of
 *  jumping at each reading, four seconds apart. Every new reading sets it right again. */
function useLiveElapsed(session: MediaSession | null, active: boolean) {
  const base = useRef<{ session: MediaSession | null; at: number; from?: number }>({ session: null, at: 0 });
  const [, tick] = useState(0);
  if (base.current.session !== session) {
    const { session: before, at, from } = base.current;
    const now = performance.now();
    // Play or pause shown at the press carries the same reading as before: the bar goes on from
    // where it had got to, and does not step back to that reading.
    const sameReading = !!before && !!session && mediaTrackKey(before) === mediaTrackKey(session) && before.elapsed === session.elapsed
      && typeof before.elapsed === "number";
    const reached = sameReading ? (from ?? before!.elapsed!) + (before!.playing === true ? (now - at) / 1000 : 0) : undefined;
    base.current = { session, at: now, from: reached };
  }
  const playing = session?.playing === true;
  useEffect(() => {
    if (!playing || !active) return;
    const timer = window.setInterval(() => tick((count) => count + 1), 500);
    return () => window.clearInterval(timer);
  }, [playing, active]);
  const elapsed = typeof session?.elapsed === "number" ? base.current.from ?? session.elapsed : session?.elapsed;
  if (typeof elapsed !== "number" || !playing) return elapsed;
  const live = elapsed + (performance.now() - base.current.at) / 1000;
  return typeof session?.duration === "number" && session.duration > 0 ? Math.min(live, session.duration) : live;
}

export function MusicProviderPlayer({ provider, session, focused, active, focusProps, onControl, onFullscreen, onAlbum }: {
  provider: Provider;
  session: MediaSession | null;
  focused: string;
  active: boolean;
  focusProps: (id: string) => MusicPlayerFocusProps;
  onControl: (action: MusicTransport) => void;
  onFullscreen: () => void;
  onAlbum?: () => void;
}) {
  const artwork = useAlbumArtwork(undefined, session, { provider, tint: true });
  const hasTrack = Boolean(session?.title);
  const liveElapsed = useLiveElapsed(session, active);
  const { options, update } = usePlayerOptions(provider, active, hasTrack, provider === "youtubeMusic" ? youtubeOptions(session) : undefined);
  const [editingVolume, setEditingVolume] = useState(false);
  const [queueOpen, setQueueOpen] = useState(false);
  const [queue, setQueue] = useState<MusicQueueSnapshot | null>();
  const queueControl = useRef<HTMLButtonElement>(null);
  const queueRequest = useRef(0);
  const volume = options && Number.isFinite(options.volume) ? Math.round(options.volume * 100) : undefined;
  const canShuffle = !!options && (provider === "spotify" || options.canShuffle === true);
  const canRepeat = !!options && (provider === "spotify" || options.canRepeat === true);
  const repeat = options?.repeat ?? "off";
  const trackKey = session ? mediaTrackKey(session) : "";
  const readQueue = playerApis[provider].queue;

  useEffect(() => {
    if (!queueOpen || !active) return;
    const request = ++queueRequest.current;
    void readQueue().then((next) => {
      if (queueRequest.current === request) setQueue(next);
    }, () => { if (queueRequest.current === request) setQueue(null); });
    return () => { queueRequest.current++; };
  }, [active, queueOpen, options?.shuffle, options?.repeat, readQueue, trackKey]);

  function openQueue() {
    setQueue(undefined);
    setQueueOpen(true);
  }

  function closeQueue() {
    queueRequest.current++;
    setQueueOpen(false);
    window.requestAnimationFrame(() => queueControl.current?.focus({ preventScroll: true }));
  }

  function selectQueueItem(id: string) {
    const item = queue?.next.find((entry) => entry.id === id && entry.canPlay !== false);
    if (!item) return;
    const request = ++queueRequest.current;
    void readQueue({ action: "jump", id, uri: item.uri }).then((next) => {
      if (queueRequest.current !== request) return;
      if (next) setQueue(next);
      else toast(t("Playback queue unavailable"), "warn");
    }, () => { if (queueRequest.current === request) toast(t("Could not control playback"), "warn"); });
  }

  useInput((action) => {
    if (action === "a") return setEditingVolume((before) => !before);
    if (!editingVolume) return false;
    if (action === "b") return setEditingVolume(false);
    if (action === "left" || action === "right" || action === "lb" || action === "rb") {
      if (volume === undefined) return "edge";
      const next = sliderJump(action, volume) ?? Math.min(100, Math.max(0, volume + (action === "left" ? -1 : 1)));
      if (next !== volume) { sliderSound(volume, next); update({ volume: next / 100 }); }
      return "silent";
    }
    if (action === "up" || action === "down") setEditingVolume(false);
    return false;
  }, Layer.view + 2, active && !queueOpen && focused === "volume" && volume !== undefined);
  useHints(editingVolume ? [["dpad", "Volume", true], ["a", "Done"], ["b", "Done"]] : [["a", "Adjust"]],
    Layer.view + 2, active && !queueOpen && focused === "volume" && volume !== undefined);

  return <>
    <MusicPlayerSurface trackKey={trackKey} title={session?.title} artist={session?.artist} album={session?.album}
      artwork={artwork} playing={session?.playing === true} elapsed={liveElapsed} duration={session?.duration}
      shuffle={options?.shuffle === true} repeat={repeat} volume={volume} queueRef={queueControl}
      selected={focused === "fullscreen" ? "stage" : focused} focusProps={(id) => focusProps(id === "stage" ? "fullscreen" : id)}
      actions={{
        previous: hasTrack ? () => onControl("previous") : undefined,
        play: hasTrack ? () => onControl("toggle") : undefined,
        next: hasTrack ? () => onControl("next") : undefined,
        shuffle: canShuffle ? () => update({ shuffle: !options?.shuffle }) : undefined,
        repeat: canRepeat ? () => update({ repeat: nextMusicRepeat(repeat) }) : undefined,
        stage: hasTrack ? onFullscreen : undefined,
        queue: hasTrack ? openQueue : undefined,
      }}
      onAlbum={onAlbum} onVolume={(value) => update({ volume: value / 100 })} onVolumeBlur={() => setEditingVolume(false)} />
    {queueOpen && active && <MusicQueueDialog priority={Layer.modal + 1} source={playerApis[provider].name}
      items={queue?.next.filter((entry) => entry.id !== queue.current?.id)
        .map(({ id, title, artist, art, canPlay }) => ({ id, title, subtitle: artist, cover: art, canPlay })) ?? []}
      loading={queue === undefined} failure={queue === null} select={selectQueueItem} close={closeQueue} />}
  </>;
}
