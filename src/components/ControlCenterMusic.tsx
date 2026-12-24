import { observeRemoteVolume } from "../musicPlayer";
import { sliderSound } from "../sound";
import { useIsPresent } from "motion/react";
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { useShallow } from "zustand/react/shallow";
import { toSrc } from "../api";
import { mediaSession, type MediaSession } from "../asterApi";
import { t } from "../i18n";
import { useInput } from "../input";
import { sliderJump } from "../rightStick";
import { selectQueuedTrack, setMusicVolume, skipTrack, toggleTrack, upcomingTrackIndices, useMusic } from "../music";
import { musicRepeatLabel, nextMusicRepeat, type MusicOptions, type MusicQueueSnapshot, type MusicTransport } from "../musicPlayer";
import { useAlbumArtwork } from "../nowPlaying";
import { onSpotifyMediaChanged, onSpotifyPlayingAnnounced, onSpotifyTrackAnnounced } from "../spotifyNowPlaying";
import { spotifyConnectPlayer, spotifyConnectQueue } from "../spotifyConnect";
import { youtubeMusicPlayer, youtubeMusicQueue } from "../youtubeMusic";
import { toast, useStore } from "../store";
import { musicFolders } from "../homeMedia";
import { useServiceLinks } from "../serviceLinks";
import { useLastMusicSource } from "../musicLastSource";
import { nextCinemaFocus as nextControl } from "../views/cinemaFocus";
import { AsterIcon } from "./AsterIcon";
import { ControlCenterMusicLibrary, type MusicSourceEntry } from "./ControlCenterMusicLibrary";
import { useHints } from "./Hints";
import { MusicQueueDialog, type QueueEntry } from "./MusicQueueDialog";
import { MusicTransportIcon } from "./MusicTransportIcon";
import { VolumeSlider } from "./VolumeSlider";
import "./control-center-music.css";

// The widget plays local music, Spotify and YouTube Music.
const sources: readonly MusicSourceEntry[] = [
  { id: "local", label: "Local music", icon: "music" },
  { id: "spotify", label: "Spotify", icon: "spotify" },
  { id: "youtubeMusic", label: "YouTube Music", icon: "youtubeMusic" },
];
type Source = MusicSourceEntry["id"];
type Remote = Exclude<Source, "local">;
type PlayerChange = Partial<MusicOptions> & { action?: MusicTransport };
type WidgetArtwork = { source: Source; url: string; tint: string | null | undefined };
type ArtworkTransition = { current?: WidgetArtwork; previous?: string; pending?: WidgetArtwork };
const externalQueue = { spotify: spotifyConnectQueue, youtubeMusic: youtubeMusicQueue };
const storageKey = "aster.controlCenter.musicSource";
/** How long a source switch keeps showing the previous cover while the new one arrives. */
const ARTWORK_HOLD = 2500;
const ARTWORK_TRANSITION_TIMEOUT = 400;

export function nextMusicControl(controls: HTMLElement[], selected: HTMLElement, action: "up" | "down" | "left" | "right") {
  const control = selected.dataset.ccWidgetControl;
  if (action === "down" && control?.startsWith("source-")) {
    const playback = controls.find((item) => item.dataset.ccWidgetControl === "choose" || item.dataset.ccWidgetControl === "playback");
    if (playback) return playback;
  }
  if (action === "up" && (control === "playback" || control === "choose")) {
    const source = controls.find((item) => item.dataset.ccWidgetControl?.startsWith("source-") && item.getAttribute("aria-pressed") === "true");
    if (source) return source;
  }
  return nextControl(controls, selected, action);
}

function storedSource(): Source {
  try { return sources.find(({ id }) => id === localStorage.getItem(storageKey))?.id ?? "local"; }
  catch { return "local"; }
}

type Spotify = { playback: MediaSession | null; options: MusicOptions | null };
/** YouTube Music's player answers with the track and the options together. */
async function readYouTube(change?: PlayerChange): Promise<Spotify> {
  const player = await youtubeMusicPlayer(change && Object.keys(change).length ? change : undefined);
  if (!player) return { playback: null, options: null };
  const { volume, shuffle, repeat } = player;
  return { playback: player.title.trim() ? { ...player, app: "YouTube Music", album: player.album ?? undefined } : null, options: { volume, shuffle, repeat } };
}
function useMusicSources(source: Source, present: boolean) {
  const local = useMusic(useShallow(({ queue, index, playing, volume, shuffle, repeat }) => ({ queue, index, playing, volume, shuffle, repeat })));
  const [spotify, setSpotify] = useState<Spotify>();
  const [youtube, setYoutube] = useState<Spotify>();
  const versions = useRef({ spotify: 0, youtubeMusic: 0 });
  const busy = useRef({ spotify: 0, youtubeMusic: 0 });
  useEffect(() => observeRemoteVolume((provider, volume) => {
    (provider === "spotify" ? setSpotify : setYoutube)(current => current?.options ? { ...current, options: { ...current.options, volume } } : current);
  }), []);
  // A Spotify track chosen anywhere in Aster shows here at once, before Spotify reports it.
  useEffect(() => onSpotifyTrackAnnounced((playback) => {
    versions.current.spotify++;
    setSpotify((previous) => ({ playback, options: previous?.options ?? null }));
  }), []);
  useEffect(() => onSpotifyPlayingAnnounced((playing) => setSpotify((previous) => previous?.playback
    ? { ...previous, playback: { ...previous.playback, playing } } : previous)), []);


  useEffect(() => {
    if (!present || source === "local") return;
    let live = true;
    let issued = 0, applied = 0;
    const refresh = async () => {
      if (busy.current[source]) return;
      const request = ++issued;
      const before = versions.current[source];
      if (source === "youtubeMusic") {
        const state = await readYouTube().catch(() => ({ playback: null, options: null }));
        if (!live || versions.current[source] !== before || request <= applied) return;
        applied = request;
        setYoutube(state);
        return;
      }
      const [playback, options] = await Promise.all([
        mediaSession(undefined, false, "spotifyConnect").catch(() => null),
        spotifyConnectPlayer().catch(() => null),
      ]);
      if (!live || versions.current[source] !== before || request <= applied) return;
      applied = request;
      setSpotify({ playback, options });
    };
    void refresh();
    const timer = window.setInterval(refresh, 1500);
    const stop = source === "spotify" ? onSpotifyMediaChanged(() => void refresh()) : () => {};
    return () => { live = false; window.clearInterval(timer); stop(); };
  }, [present, source]);

  const send = async (provider: Remote, change: PlayerChange) => {
    const before = ++versions.current[provider];
    busy.current[provider]++;
    try {
      const { action, ...options } = change;
      if (provider === "youtubeMusic") {
        const state = await readYouTube(change);
        if (versions.current[provider] === before) setYoutube(state);
      } else if (action) {
        const playback = await mediaSession(action, false, "spotifyConnect");
        if (versions.current[provider] === before) setSpotify((previous) => ({ playback, options: previous?.options ?? null }));
      } else {
        const next = await spotifyConnectPlayer(options);
        if (versions.current[provider] === before) setSpotify((previous) => ({ playback: previous?.playback ?? null, options: next }));
      }
    } catch {
      if (versions.current[provider] === before) toast(t("Playback control is unavailable"), "warn");
    } finally { busy.current[provider]--; }
  };

  const track = local.queue[local.index];
  const remote = source === "spotify" ? spotify : source === "youtubeMusic" ? youtube : undefined;
  const session = remote?.playback ?? null;
  const { cover, coverSettled, tint, tintReady } = useAlbumArtwork(source === "local" ? track : undefined, session,
    { provider: source === "local" ? undefined : source, tint: true });
  const trackInfo = source === "local" ? track : session;
  const playback = source === "local" ? local : session;
  const options = source === "local" ? { volume: local.volume / 100, shuffle: local.shuffle, repeat: local.repeat } : remote?.options;
  const ready = source === "local" || remote !== undefined;
  return {
    title: trackInfo?.title, artist: trackInfo?.artist, album: trackInfo?.album, uri: session?.uri,
    cover, coverSettled, tint, tintReady, playing: !!playback?.playing,
    ready, options, canSkip: source !== "local" || local.queue.length > 1,
    localQueue: local.queue, localIndex: local.index, localShuffle: local.shuffle,
    canShuffle: source === "local" ? local.queue.length > 1 : !!options,
    canRepeat: source === "local" ? !!track : !!options,
    send,
  };
}

let widgetSource: Source | undefined;
/** The last source followed because it started playing: followed once, not at every opening. */
let followedSource: Source | undefined;
const widgetSourceWatchers = new Set<() => void>();
function watchWidgetSource(changed: () => void) {
  widgetSourceWatchers.add(changed);
  return () => { widgetSourceWatchers.delete(changed); };
}
function pickWidgetSource(next: Source) {
  if (widgetSource === next) return;
  widgetSource = next;
  widgetSourceWatchers.forEach((changed) => changed());
}

/** Only the sources the user has connected (a music folder, a Spotify or YouTube Music sign-in) and the one chosen,
    kept for the next time the widget opens. */
function useWidgetSource() {
  const hasFolder = useStore((state) => musicFolders(state.settings?.aster).some((folder) => folder.path.trim().length > 0));
  const spotifyLinked = useServiceLinks((links) => links.spotifyWeb || links.spotifyProfile || links.spotifyConnect);
  const youtubeLinked = useServiceLinks((links) => links.youtubeMusic);
  const connected = sources.filter(({ id }) => id === "local" ? hasFolder : id === "spotify" ? spotifyLinked : youtubeLinked);
  // The source that played last comes first; with nothing played yet, the one chosen the last time.
  const played = useLastMusicSource((state) => state.source);
  // One choice for the card and the expanded widget: «Expand» opens the source the card was showing.
  const picked = useSyncExternalStore(watchWidgetSource, () => widgetSource);
  useEffect(() => {
    if (played && played !== followedSource) { followedSource = played; pickWidgetSource(played); }
  }, [played]);
  const chosen = picked ?? played ?? storedSource();
  const source: Source = connected.some(({ id }) => id === chosen) ? chosen : connected[0]?.id ?? "local";
  const choose = (next: Source) => {
    pickWidgetSource(next);
    try { localStorage.setItem(storageKey, next); } catch {}
  };
  return { connected, source, choose };
}

/* The card on the dashboard holds the player; the expanded widget is the library alone, and B
   goes back to the player. */
export function ControlCenterMusic({ active, priority, preview = false, expand, back }: {
  active: boolean;
  priority: number;
  preview?: boolean;
  expand?: () => void;
  back?: () => void;
  leave?: (action: () => void, restore?: boolean) => void;
}) {
  return preview ? <MusicWidgetPlayer expand={expand} active={active} priority={priority} /> : <MusicLibraryPage active={active} priority={priority} back={back} />;
}

function MusicLibraryPage({ active, priority, back }: { active: boolean; priority: number; back?: () => void }) {
  const present = useIsPresent();
  const { connected, source, choose } = useWidgetSource();
  return <ControlCenterMusicLibrary sources={connected.length ? connected : sources.slice(0, 1)} source={source}
    selectSource={choose} back={back} active={active && present} priority={priority} />;
}

function MusicWidgetPlayer({ active, priority, expand }: { active: boolean; priority: number; expand?: () => void }) {
  const present = useIsPresent();
  const { connected, source, choose } = useWidgetSource();
  const [editing, setEditing] = useState(false);
  const [queueOpen, setQueueOpen] = useState(false);
  const [remoteQueue, setRemoteQueue] = useState<MusicQueueSnapshot | null>();
  const [draft, setDraft] = useState<{ source: Remote; value: number }>();
  const panel = useRef<HTMLElement>(null);
  const volumeSlider = useRef<HTMLInputElement>(null);
  const queueButton = useRef<HTMLButtonElement>(null);
  const queueSession = useRef(0);
  const queueBusy = useRef(false);
  const volumeUpdate = useRef<{ timer: number; source: Remote; value: number } | undefined>(undefined);
  const playback = useMusicSources(source, present);
  const [shownArtwork, setShownArtwork] = useState<ArtworkTransition>({});
  const wantedArtworkUrl = playback.cover ? toSrc(playback.cover) : undefined;
  const wantedArtwork = useRef({ source, url: wantedArtworkUrl });
  wantedArtwork.current = { source, url: wantedArtworkUrl };
  // Switching source keeps the cover on screen until the new source's cover is decoded (at most
  // a short while, in case it has none), then cross-fades: never the placeholder in between.
  const switched = useRef({ source, at: 0 });
  if (switched.current.source !== source) switched.current = { source, at: Date.now() };
  const switchedAt = switched.current.at;
  const [, setExpired] = useState(0);
  useEffect(() => {
    const timer = window.setTimeout(() => setExpired((n) => n + 1), ARTWORK_HOLD);
    return () => window.clearTimeout(timer);
  }, [source]);
  const holding = Date.now() - switchedAt < ARTWORK_HOLD && (!playback.ready || !!playback.title);
  const artwork = shownArtwork.current?.source === source || holding ? shownArtwork.current : undefined;
  const currentArtworkUrl = artwork?.url;
  const previousArtworkUrl = currentArtworkUrl ? shownArtwork.previous : undefined;
  function finishArtworkTransition(current: string, previous: string) {
    setShownArtwork((frame) => {
      if (frame.current?.url !== current || frame.previous !== previous) return frame;
      const { pending } = frame;
      if (pending && pending.source === wantedArtwork.current.source && pending.url === wantedArtwork.current.url) {
        return { current: pending, previous: current };
      }
      return { current: frame.current };
    });
  }
  useEffect(() => {
    if (!currentArtworkUrl || !previousArtworkUrl) return;
    const timer = window.setTimeout(
      () => finishArtworkTransition(currentArtworkUrl, previousArtworkUrl), ARTWORK_TRANSITION_TIMEOUT);
    return () => window.clearTimeout(timer);
  }, [currentArtworkUrl, previousArtworkUrl]);
  const options = playback.options;
  const volume = Math.round(draft?.source === source ? draft.value : (options?.volume ?? 0) * 100);
  const hasTrack = !!playback.title;
  const queueSnapshot = queueOpen && source !== "local" ? remoteQueue : null;
  const externalItems = queueSnapshot?.next.filter((item) => item.id !== queueSnapshot.current?.id) ?? [];
  const queueItems: QueueEntry[] = !queueOpen ? [] : source === "local"
    ? upcomingTrackIndices(playback.localQueue.length, playback.localIndex, playback.localShuffle, options?.repeat).map((index) => {
      const track = playback.localQueue[index];
      return { id: String(index), title: track.title, path: track.path,
        subtitle: [track.artist, track.album].filter(Boolean).join(" · "), cover: track.cover };
    }) : externalItems.map((item) => ({
      id: item.id, title: item.title, subtitle: item.artist, cover: item.art, canPlay: item.canPlay,
    }));
  const style = artwork?.tint ? { "--cc-album-tint": artwork.tint } as CSSProperties : undefined;
  useEffect(() => {
    if (!wantedArtworkUrl) {
      if (playback.ready && playback.coverSettled) {
        setShownArtwork((frame) => frame.current ? {} : frame);
      }
      return;
    }
    if (!playback.tintReady) return;
    let live = true;
    const url = wantedArtworkUrl;
    const image = new Image();
    image.src = url;
    void image.decode().then(() => {
      if (!live) return;
      const current = { source, url, tint: playback.tint };
      setShownArtwork((frame) => {
        if (frame.current?.url === url) return { ...frame, current, pending: undefined };
        // Let the visible composite finish before replacing either of its two layers.
        if (frame.previous) return { ...frame, pending: current };
        return { current, previous: frame.current?.url };
      });
    }, () => {
      if (live) setShownArtwork((frame) => frame.current ? {} : frame);
    });
    return () => { live = false; };
  }, [source, wantedArtworkUrl, playback.coverSettled, playback.ready, playback.tint, playback.tintReady]);
  useEffect(() => {
    const card = panel.current?.closest<HTMLElement>(".cc-widget-music");
    if (!card || !artwork?.tint) return;
    card.style.setProperty("--cc-music-card-accent", artwork.tint);
    return () => { card.style.removeProperty("--cc-music-card-accent"); };
  }, [artwork?.tint]);
  useEffect(() => {
    if (!queueOpen || source === "local") return;
    const before = ++queueSession.current;
    queueBusy.current = true;
    void externalQueue[source]().then((snapshot) => {
      if (queueSession.current === before) setRemoteQueue(snapshot);
    }, () => { if (queueSession.current === before) setRemoteQueue(null); }).finally(() => {
      if (queueSession.current === before) queueBusy.current = false;
    });
    return () => { queueSession.current++; queueBusy.current = false; };
  }, [queueOpen, source, options?.shuffle, options?.repeat, playback.uri, playback.title, playback.artist, playback.album]);

  function playQueueItem(id: string) {
    if (source === "local") return selectQueuedTrack(Number(id));
    const entry = externalItems.find((item) => item.id === id);
    if (!entry || queueBusy.current) return;
    const before = ++queueSession.current;
    queueBusy.current = true;
    void externalQueue[source]({ action: "jump", id, uri: entry.uri }).then((snapshot) => {
      if (queueSession.current !== before) return;
      if (snapshot) setRemoteQueue(snapshot);
      else toast(t("Playback queue unavailable"), "warn");
    }, () => {
      if (queueSession.current === before) toast(t("Could not control playback"), "warn");
    }).finally(() => { if (queueSession.current === before) queueBusy.current = false; });
  }

  function applyVolume() {
    const next = volumeUpdate.current;
    if (!next) return;
    window.clearTimeout(next.timer);
    volumeUpdate.current = undefined;
    void playback.send(next.source, { volume: next.value / 100 }).finally(() => {
      setDraft((current) => current?.source === next.source && current.value === next.value ? undefined : current);
    });
  }

  function adjustVolume(value: number) {
    if (!options) return;
    const next = Math.min(100, Math.max(0, value));
    if (source === "local") return setMusicVolume(next);
    if (volumeUpdate.current?.source !== source) applyVolume();
    window.clearTimeout(volumeUpdate.current?.timer);
    setDraft({ source, value: next });
    volumeUpdate.current = { source, value: next, timer: window.setTimeout(applyVolume, 95) };
  }

  function selectSource(next: Source) {
    if (next === source) return;
    applyVolume();
    setEditing(false);
    choose(next);
  }

  function change(change: PlayerChange) {
    if (source !== "local") { void playback.send(source, change); return; }
    if (change.action === "toggle") toggleTrack();
    else if (change.action) skipTrack(change.action === "next" ? 1 : -1);
    else if (change.repeat !== undefined) useMusic.setState({ repeat: change.repeat });
    else if (change.shuffle !== undefined) useMusic.setState({ shuffle: change.shuffle });
  }

  function stopEditing() {
    applyVolume();
    setEditing(false);
  }

  useInput((action) => {
    if (editing && options) {
      const jump = sliderJump(action, volume);
      if (jump !== undefined || action === "left" || action === "right") {
        const next = jump ?? volume + (action === "left" ? -1 : 1);
        if (next === volume) return "silent";
        sliderSound(volume, next);
        adjustVolume(next);
        return "silent";
      }
      if (action === "a" || action === "b") return stopEditing();
      if (action === "up" || action === "down") stopEditing();
    }
    if (action === "a" && options && volumeSlider.current?.ownerDocument.activeElement === volumeSlider.current) return setEditing(true);
    // Y belongs to the dashboard: on every widget it only picks the widget up to move it.
    if (hasTrack && action === "x") return change({ action: "toggle" });
    // L2 / R2: the source before and after, as far as the first and the last.
    if ((action === "lt" || action === "rt") && connected.length > 1) {
      const next = connected[connected.findIndex(({ id }) => id === source) + (action === "lt" ? -1 : 1)];
      if (!next) return "edge";
      return selectSource(next.id);
    }
    return false;
  }, priority, active && present && !queueOpen);
  useHints([["dpad", "Volume", true], ["a", "Done"], ["b", "Done"]], priority, active && present && !queueOpen && editing && !!options);

  const playLabel = playback.playing ? "Pause playback" : "Resume playback";
  const repeatInfo = options?.repeat && options.repeat !== "off" ? t(musicRepeatLabel(options.repeat)) : `${t("Repeat")} · ${t("Off")}`;
  const shuffleInfo = `${t("Shuffle")} · ${t(options?.shuffle ? "On" : "Off")}`;
  return <><section className="cc-music-player cc-music-preview"
    data-playing-track={hasTrack} data-music-source={source} data-track-tinted={!!artwork?.tint} ref={panel} aria-label={t("Music")} style={style} inert={queueOpen}>
    <div className="cc-music-backdrop" aria-hidden="true">
      {currentArtworkUrl && <div className="cc-music-backdrop-art">
        {previousArtworkUrl && <img key={previousArtworkUrl} src={previousArtworkUrl} alt="" className="is-loaded is-previous" draggable={false} />}
        <img key={currentArtworkUrl} src={currentArtworkUrl} alt="" className="is-loaded is-current" draggable={false}
          onAnimationEnd={(event) => {
            if (previousArtworkUrl && event.animationName === "cc-music-art-in") {
              finishArtworkTransition(currentArtworkUrl, previousArtworkUrl);
            }
          }} />
      </div>}
      <AsterIcon name="music" />
    </div>
    {connected.length > 1 && <div className="cc-music-sources" aria-label={t("Music sources")} role="group">
      {connected.map(({ id, icon, label }) => <button key={id} type="button" className="cc-music-source"
        data-cc-widget-control={`source-${id}`} aria-pressed={source === id} aria-label={t(label)} onClick={() => selectSource(id)}>
        <AsterIcon name={icon} />
      </button>)}
    </div>}
    <div className="cc-music-now">
      {hasTrack ? <div className="cc-track-name cc-preview-change" key={JSON.stringify([source, playback.uri, playback.title, playback.artist, playback.album])}>
        <strong>{playback.title}</strong>
        {playback.artist && <span>{playback.artist}</span>}
        {playback.album && <span className="cc-music-album">{playback.album}</span>}
      </div> : <button type="button" className="cc-music-choose" data-cc-widget-control="choose" onClick={expand}>
        {t("Choose a track")}
      </button>}
    </div>
    <div className="cc-music-transport" aria-label={t("Playback controls")} role="group">
      <button type="button" data-cc-widget-control="previous" disabled={!hasTrack || !playback.canSkip} aria-label={t("Previous track")}
        onClick={() => change({ action: "previous" })}><MusicTransportIcon name="previous" /></button>
      <button type="button" className="cc-music-play" data-cc-widget-control="playback" disabled={!hasTrack} aria-label={t(playLabel)}
        onClick={() => change({ action: "toggle" })}><MusicTransportIcon name={playback.playing ? "pause" : "play"} /></button>
      <button type="button" data-cc-widget-control="next" disabled={!hasTrack || !playback.canSkip} aria-label={t("Next track")}
        onClick={() => change({ action: "next" })}><MusicTransportIcon name="next" /></button>
    </div>
    <div className="cc-music-secondary">
      <button type="button" data-cc-widget-control="shuffle" disabled={!playback.canShuffle || !options}
        aria-label={shuffleInfo} aria-pressed={!!options?.shuffle}
        onClick={() => change({ shuffle: !options?.shuffle })}><MusicTransportIcon name="shuffle" /></button>
      <button type="button" data-cc-widget-control="repeat" disabled={!playback.canRepeat || !options}
        aria-label={repeatInfo} data-repeat={options?.repeat ?? "off"} aria-pressed={!!options && options.repeat !== "off"}
        onClick={() => change({ repeat: nextMusicRepeat(options?.repeat ?? "off") })}><MusicTransportIcon name="repeat" />
        {options?.repeat === "one" && <small aria-hidden="true">1</small>}
      </button>
      <button type="button" ref={queueButton} data-cc-widget-control="queue" aria-haspopup="dialog" disabled={source !== "local" && !hasTrack}
        aria-label={t("Playback queue")} onClick={() => { setRemoteQueue(undefined); setQueueOpen(true); }}>
        <MusicTransportIcon name="options" />
      </button>
    </div>
    <div className={`cc-music-volume${editing ? " is-editing" : ""}`}
      onBlur={(event) => {
        if (editing && !event.currentTarget.contains(event.relatedTarget)) { applyVolume(); setEditing(false); }
      }}>
      <AsterIcon name="audio" />
      <VolumeSlider value={volume} label={t("Music volume")} focused={editing} onChange={adjustVolume}
        disabled={!options} ref={volumeSlider} data-cc-widget-control="volume" />
      {options && <output>{volume}%</output>}
    </div>
  </section>
  {queueOpen && <MusicQueueDialog page={queueButton.current?.ownerDocument} items={queueItems} close={() => {
    setQueueOpen(false);
    queueButton.current?.ownerDocument.defaultView?.requestAnimationFrame(() => queueButton.current?.focus({ preventScroll: true }));
  }} source={t(sources.find(({ id }) => id === source)?.label ?? "Music")} priority={priority + 1}
    loading={source !== "local" && remoteQueue === undefined} failure={source !== "local" && remoteQueue === null}
    select={playQueueItem} />}</>;
}
