import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type MutableRefObject, type ReactNode } from "react";
import { toSrc } from "../api";
import { t } from "../i18n";
import { stageText } from "../locales/now-playing-stage";
import { useLyrics, type LyricsTrack } from "../lyrics";
import { lineAtTime } from "../lyricsCore";
import { Img } from "./Img";
import "./now-playing-lyrics.css";

/** Lines light up a moment early, as the singer breathes in. */
const LEAD = .12;
/** The current line sits this far down the view. */
const ANCHOR = .37;
/** After a manual scroll, following the song resumes after this long. */
const MANUAL_IDLE = 4000;
/** Seconds for the scroll to cover most of the distance to the next line. */
const SCROLL_EASE = .16;

export type LyricsScroll = (direction: -1 | 1) => void;

type Props = {
  track?: LyricsTrack;
  title?: string;
  artist?: string;
  cover?: string | null;
  active: boolean;
  playing: boolean;
  /** Playback position in seconds, or null when the provider doesn't report one. */
  readPosition: (() => number) | null;
  scrollRef: MutableRefObject<LyricsScroll | undefined>;
  /** Transport shown left of the cover; it opens with a width animation that slides the cover and title aside. */
  transport?: ReactNode;
  transportShown?: boolean;
};

const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

export function NowPlayingLyrics({ track, title, artist, cover, active, playing, readPosition, scrollRef, transport, transportShown = false }: Props) {
  const lyrics = useLyrics(track, active);
  const scroller = useRef<HTMLDivElement>(null);
  const lineNodes = useRef<Array<HTMLLIElement | null>>([]);
  const [current, setCurrent] = useState(-1);
  const [manual, setManual] = useState(false);
  const state = useRef({ current: -1, manualUntil: 0, target: null as number | null, position: readPosition, playing, wake: () => {} });
  state.current.position = readPosition;
  state.current.playing = playing;
  const ready = lyrics.state === "ready" ? lyrics : null;
  const synced = !!ready?.synced && !!readPosition;
  const lines = ready?.lines;
  const coverSrc = cover ? toSrc(cover) : undefined;

  const anchorTop = (index: number) => {
    const view = scroller.current;
    const node = lineNodes.current[Math.max(0, index)];
    if (!view || !node) return null;
    const top = node.offsetTop + node.offsetHeight / 2 - view.clientHeight * ANCHOR;
    return Math.max(0, Math.min(view.scrollHeight - view.clientHeight, top));
  };

  // A new track or new lyrics start from the top without animating across the old song.
  useLayoutEffect(() => {
    state.current.current = -1;
    state.current.target = null;
    state.current.manualUntil = 0;
    setCurrent(-1);
    setManual(false);
    if (scroller.current) scroller.current.scrollTop = 0;
  }, [lines]);

  // One frame loop follows the clock and eases the scroll; it only runs while the view is on screen.
  useEffect(() => {
    const view = scroller.current;
    if (!active || !view || !lines?.length) return;
    let frame = 0;
    let last = performance.now();
    let lastRead = 0;
    const step = (now: number) => {
      frame = 0;
      if (document.hidden) return;
      const delta = Math.min(.1, Math.max(0, (now - last) / 1000));
      last = now;
      const own = state.current;
      // While paused the position only moves on a seek, so a few reads a second are enough.
      if (synced && own.position && (own.playing || now - lastRead > 200)) {
        lastRead = now;
        const index = lineAtTime(lines, own.position() + LEAD);
        if (index !== own.current) {
          own.current = index;
          setCurrent(index);
          if (now >= own.manualUntil) own.target = anchorTop(index);
        }
      }
      if (own.manualUntil && now >= own.manualUntil) {
        own.manualUntil = 0;
        setManual(false);
        if (synced) own.target = anchorTop(own.current);
      }
      if (own.target !== null) {
        const distance = own.target - view.scrollTop;
        if (Math.abs(distance) < .5 || reducedMotion()) {
          view.scrollTop = own.target;
          own.target = null;
        } else {
          view.scrollTop += distance * (1 - Math.exp(-delta / SCROLL_EASE * 2.3));
        }
      }
      // Unsynced text only needs frames while a manual scroll eases into place.
      if (synced || own.target !== null || own.manualUntil) frame = requestAnimationFrame(step);
    };
    const resume = () => {
      if (!document.hidden && !frame) { last = performance.now(); frame = requestAnimationFrame(step); }
    };
    state.current.wake = resume;
    resume();
    document.addEventListener("visibilitychange", resume);
    return () => {
      state.current.wake = () => {};
      cancelAnimationFrame(frame);
      document.removeEventListener("visibilitychange", resume);
    };
  }, [active, lines, synced]);

  // Keep the current line in place when the layout changes size (window, font, scale).
  useEffect(() => {
    const view = scroller.current;
    if (!view || !synced) return;
    const observer = new ResizeObserver(() => {
      if (state.current.manualUntil) return;
      const top = anchorTop(state.current.current);
      if (top !== null) { view.scrollTop = top; state.current.target = null; }
    });
    observer.observe(view);
    return () => observer.disconnect();
  }, [synced, lines]);

  const holdManual = () => {
    state.current.target = null;
    if (!synced) return;
    state.current.manualUntil = performance.now() + MANUAL_IDLE;
    setManual(true);
    state.current.wake();
  };

  scrollRef.current = (direction) => {
    const view = scroller.current;
    if (!view || !lines?.length) return;
    const base = state.current.target ?? view.scrollTop;
    holdManual();
    const distance = Math.max(80, view.clientHeight * .22) * direction;
    state.current.target = Math.max(0, Math.min(view.scrollHeight - view.clientHeight, base + distance));
    state.current.wake();
  };

  const status = !title ? t("Choose a track to play")
    : lyrics.state === "loading" ? stageText("Looking for lyrics…")
    : lyrics.state === "none" ? stageText("Lyrics not available") : "";
  const style = coverSrc ? { "--np-lyrics-cover": `url("${coverSrc.replace(/["\\]/g, "\\$&")}")` } as CSSProperties : undefined;

  return <div className="np-lyrics" data-synced={synced} data-manual={manual} data-playing={playing} style={style}>
    <div className="np-lyrics-backdrop" aria-hidden="true" />
    <header className="np-lyrics-header">
      {transport && <div className="np-lyrics-transport" data-shown={transportShown} inert={!transportShown} aria-hidden={!transportShown}>
        <div className="np-lyrics-transport-clip">{transport}</div>
      </div>}
      <div className="np-lyrics-cover" aria-hidden="true">
        <svg viewBox="0 0 64 64" fill="none"><circle cx="32" cy="32" r="24" fill="currentColor" opacity=".26" />
          <circle cx="32" cy="32" r="17" stroke="currentColor" opacity=".65" /><circle cx="32" cy="32" r="5" fill="currentColor" /></svg>
        {cover && <Img srcs={[cover]} />}
      </div>
      <div className="np-lyrics-heading">
        <h1>{title || stageText("Lyrics")}</h1>
        {artist && <p>{artist}</p>}
      </div>
    </header>
    {ready && lines ? <div className="np-lyrics-scroll" ref={scroller} onWheel={holdManual} onTouchMove={holdManual}
      tabIndex={-1} aria-label={stageText("Lyrics")}>
      <ol className="np-lyrics-lines" aria-live="off">
        {lines.map((line, index) => {
          const phase = !synced ? "plain" : index === current ? "current" : index < current ? "past" : "next";
          return <li key={index} ref={(node) => { lineNodes.current[index] = node; }} data-phase={phase}
            className={line.instrumental ? "is-instrumental" : undefined}
            aria-current={phase === "current" ? "true" : undefined}>
            {line.instrumental ? (synced ? <span role="img" aria-label={stageText("Instrumental")}>♪</span> : null) : line.text}
          </li>;
        })}
      </ol>
    </div> : <div className="np-lyrics-status" role="status">
      <p>{status}</p>
      {lyrics.state === "none" && title && <span>{stageText("No lyrics were found for this track.")}</span>}
    </div>}
    {ready && !synced && <footer className="np-lyrics-footer">
      <span>{stageText("These lyrics aren’t synced")}</span>
    </footer>}
  </div>;
}
