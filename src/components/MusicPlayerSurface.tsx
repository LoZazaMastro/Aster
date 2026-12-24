import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type HTMLAttributes, type Ref } from "react";
import { toSrc } from "../api";
import { t } from "../i18n";
import { musicRepeatLabel, musicTimeLabel, type MusicRepeat } from "../musicPlayer";
import { AsterIcon } from "./AsterIcon";
import { MusicTransportIcon } from "./MusicTransportIcon";
import { VolumeSlider } from "./VolumeSlider";
import "./raised-key.css";

export type MusicPlayerAction = "previous" | "play" | "next" | "shuffle" | "repeat" | "stage" | "queue";
type Control = MusicPlayerAction | "album" | "volume";
export type MusicPlayerFocusProps = Pick<HTMLAttributes<HTMLElement>, "onFocus"> & Record<`data-${string}`, string>;
type Artwork = { cover?: string | null; tint?: string | null; tintReady: boolean };
type DisplayedArt = { url: string; tint?: string | null };
type ArtLayers = { current: DisplayedArt; previous?: DisplayedArt };
export const neutralPlayerTint = "#666666";

/** The cover the last player on screen showed, whichever source it was. A player that
    appears, or that switches source, keeps it until its own cover is decoded. */
let lastShown: ArtLayers["current"] | undefined;
/** Decoded covers kept in memory, so a player that appears draws them on its first frame. */
const decodedCovers = new Map<string, HTMLImageElement>();
function keepDecoded(url: string, image: HTMLImageElement) {
  const copy = new Image();
  copy.src = url;
  decodedCovers.set(url, copy);
  if (decodedCovers.size > 12) decodedCovers.delete(decodedCovers.keys().next().value!);
  void image;
}

function usePlayerArtwork({ cover, tint, tintReady }: Artwork, hasTrack = true) {
  const candidate = cover ? toSrc(cover) : undefined;
  const images = useRef(new Map<string, HTMLImageElement>());
  const [layers, setLayers] = useState<ArtLayers | undefined>(() => {
    // A cover already decoded once shows at once; otherwise the last one shown waits under it.
    if (candidate && decodedCovers.has(candidate) && tintReady) return { current: { url: candidate, tint } };
    return lastShown && hasTrack ? { current: lastShown } : undefined;
  });
  const [decoded, setDecoded] = useState<HTMLImageElement>();
  // The cover the player opens with is already on screen elsewhere: it shows without an entrance.
  const [inherited] = useState(() => layers?.current.url);
  // Nothing to play: the placeholder is the right picture, not the previous cover.
  useEffect(() => { if (!hasTrack && !candidate) setLayers(undefined); }, [hasTrack, candidate]);
  useEffect(() => { if (layers?.current) lastShown = layers.current; }, [layers]);

  useEffect(() => {
    if (!candidate || layers?.current.url === candidate) return;
    const image = images.current.get(candidate);
    if (!image) return;
    let active = true;
    void image.decode().then(() => {
      if (active && image.naturalWidth >= 8) { keepDecoded(candidate, image); setDecoded(image); }
    }, () => {});
    return () => { active = false; };
  }, [candidate, layers?.current.url]);

  useLayoutEffect(() => {
    if (!candidate || !tintReady || !decoded || decoded !== images.current.get(candidate)) return;
    setLayers((old) => {
      if (old?.current.url === candidate && old.current.tint === tint) return old;
      const previous = old?.current.url === candidate ? old.previous : old?.current;
      return { current: { url: candidate, tint }, previous };
    });
  }, [candidate, decoded, tint, tintReady]);

  const urls = [...new Set([layers?.previous?.url, layers?.current.url, candidate])];
  return {
    tint: layers ? layers.current.tint ?? null : undefined,
    content: <span className="music-bp-art music-bp-player-art" aria-hidden="true">
      <AsterIcon name="music" />
      {urls.map((url) => url && <img key={url} alt="" draggable={false} src={url}
        className={url === layers?.current.url ? "is-current" : url === layers?.previous?.url ? "is-previous" : undefined}
        style={url === inherited ? { animation: "none" } : undefined}
        ref={(image) => {
          if (image) images.current.set(url, image);
          else images.current.delete(url);
        }} />)}
    </span>,
  };
}

export function MusicPlayerSurface({ trackKey, title, artist, album, error, artwork, playing, elapsed = 0, duration = 0,
  shuffle, repeat, volume, selected, actions, focusProps, onAlbum, onVolume, onVolumeBlur, queueRef, onTint,
}: {
  trackKey?: string;
  title?: string;
  artist?: string;
  album?: string;
  error?: string;
  artwork: Artwork;
  playing: boolean;
  elapsed?: number;
  duration?: number;
  shuffle: boolean;
  repeat: MusicRepeat;
  volume?: number;
  selected?: string;
  actions: Partial<Record<MusicPlayerAction, () => void>>;
  focusProps: (id: Control) => MusicPlayerFocusProps;
  onAlbum?: () => void;
  onVolume: (value: number) => void;
  onVolumeBlur?: () => void;
  queueRef?: Ref<HTMLButtonElement>;
  onTint?: (tint: string | null) => void;
}) {
  const displayed = usePlayerArtwork(artwork, !!title);
  useEffect(() => { if (displayed.tint !== undefined) onTint?.(displayed.tint); }, [displayed.tint, onTint]);
  const end = Number.isFinite(duration) ? Math.max(0, duration) : 0;
  const position = Number.isFinite(elapsed) ? Math.max(0, Math.min(elapsed, end)) : 0;

  // A control that has just acted answers with a ripple: the state it changed (play, shuffle, repeat,
  // the track when skipping) restarts the ripple of that button, whether it was pressed on the pad or clicked.
  const [pulse, setPulse] = useState<{ id: MusicPlayerAction; n: number } | null>(null);
  const bump = (id: MusicPlayerAction) => setPulse((last) => ({ id, n: (last?.n ?? 0) + 1 }));
  const seen = useRef({ playing, shuffle, repeat, trackKey });
  useEffect(() => {
    const was = seen.current;
    seen.current = { playing, shuffle, repeat, trackKey };
    if (was.trackKey !== trackKey) { if (selected === "previous" || selected === "next") bump(selected); return; }
    // Skipping can pause and resume on the way: the ripple stays on the skip key that was pressed.
    if (was.playing !== playing) { if (selected !== "previous" && selected !== "next") bump("play"); }
    else if (was.shuffle !== shuffle) bump("shuffle");
    else if (was.repeat !== repeat) bump("repeat");
  }, [playing, shuffle, repeat, trackKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const button = (id: MusicPlayerAction, label: string, pressed?: boolean, labeled = false) => <button type="button"
    ref={id === "queue" ? queueRef : undefined} disabled={(!!title || id === "stage") && !actions[id]} aria-disabled={!actions[id] || undefined} className={`aster-small-button music-bp-transport-button raised-key${id === "play" ? " raised-key-primary" : ""}${selected === id ? " is-focused" : ""}${id === "play" && playing ? " is-playing" : ""}`}
    data-music-control={id} aria-label={t(label)} title={t(label)} aria-pressed={pressed}
    {...focusProps(id)} onClick={actions[id]}>
    {pulse?.id === id && <span key={pulse.n} className="music-bp-press" aria-hidden="true" />}
    <span className="music-bp-control-icon raised-key-icon" aria-hidden="true"
      key={id === "play" ? String(playing) : id === "shuffle" || id === "repeat" ? String(pressed) + repeat : id}>
      {id === "stage" ? <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round">
        <path d="M8 4H4v4m12-4h4v4M4 16v4h4m12-4v4h-4" />
      </svg> : <MusicTransportIcon name={id === "queue" ? "options" : id === "play" && playing ? "pause" : id} />}
    </span>
    {labeled && <span>{t(label)}</span>}
    {id === "repeat" && actions.repeat && repeat === "one" && <sup className="music-bp-repeat-one" aria-hidden="true">1</sup>}
  </button>;

  return <section className="music-bp-transport music-bp-feature music-bp-player raised-key-scope" aria-label={t("Playback controls")}
    style={{ "--music-tint": displayed.tint ?? neutralPlayerTint } as CSSProperties}>
    <div className="music-bp-player-cover">
      {displayed.content}
      {onAlbum && album ? <button type="button" className={`music-bp-cover-link${selected === "album" ? " is-focused" : ""}`}
        aria-label={album} {...focusProps("album")} onClick={onAlbum} /> : null}
    </div>
    <div className="music-bp-player-meta" key={trackKey}>
      <strong>{title || t("Choose a track to play")}</strong>
      {error ? <small role="status">{error}</small> : <>{artist && <small>{artist}</small>}{album && <small>{album}</small>}</>}
      <div className="music-bp-elapsed">
        <span aria-hidden="true">{musicTimeLabel(position)}</span>
        <progress value={position} max={end || 1} aria-label={t("Playback progress")}
          aria-valuetext={musicTimeLabel(position) + " / " + musicTimeLabel(end)} />
        <span aria-hidden="true">{musicTimeLabel(end)}</span>
      </div>
    </div>
    <div className="music-bp-controls">
      <div className="music-bp-player-commands music-bp-player-primary">
        {button("previous", "Previous track")}{button("play", playing ? "Pause" : "Play music")}{button("next", "Next track")}
      </div>
      <div className="music-bp-player-commands music-bp-player-modes">
        {button("shuffle", "Shuffle", !!actions.shuffle && shuffle)}
        {button("repeat", repeat === "off" ? "Repeat queue" : musicRepeatLabel(repeat), !!actions.repeat && repeat !== "off")}
      </div>
      {button("stage", "Now playing", undefined, true)}
      <div className="music-bp-volume">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="M3 9v6h4l5 4V5L7 9H3zm12 0c1.8 1.7 1.8 4.3 0 6m2.6-8.6c3 3.1 3 8.1 0 11.2" />
        </svg>
        <VolumeSlider {...focusProps("volume")} data-music-control="volume" value={volume ?? 0} label={t("Music volume")}
          disabled={volume === undefined} focused={selected === "volume"} onChange={onVolume} onBlur={onVolumeBlur} />
        <span>{volume === undefined ? "—" : volume + "%"}</span>
      </div>
      {button("queue", "Playback queue", undefined, true)}
    </div>
  </section>;
}
