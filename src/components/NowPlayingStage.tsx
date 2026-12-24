import { setNowPlayingPadLight } from "../padLight";
import { AnimatePresence, motion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { language, t } from "../i18n";
import { Layer, useInput, type Action } from "../input";
import { ScopedHintBar, type Hint } from "./Hints";
import { stageText } from "../locales/now-playing-stage";
import { useStore } from "../store";
import { useSurfaceSuspended } from "../surface";
import { accentForImage } from "../util";
import { useInterfaceAccent } from "../artworkAccent";
import { cachedForecast, fetchWeatherForecast, weatherCacheKey, weatherConditionName, weatherCoordinates, WEATHER_REFRESH_MS } from "../weatherLocations";
import { Img } from "./Img";
import { MusicTransportIcon } from "./MusicTransportIcon";
import { NowPlayingLyrics, type LyricsScroll } from "./NowPlayingLyrics";
import type { LyricsTrack } from "../lyrics";
import { coverOptions, layoutOptions, readNowPlayingOptions, saveNowPlayingOptions } from "./NowPlayingPreferences";
import { NowPlayingVisuals, stageEffects, type VisualLevels } from "./NowPlayingVisuals";
import { useClock } from "./TopBar";
import { timeText } from "../clock";
import { WeatherMark } from "./WeatherMark";
import "./now-playing-stage.css";

type Props = {
  title?: string;
  artist?: string;
  album?: string;
  cover?: string | null;
  playing: boolean;
  onToggle: () => void;
  onPrevious: () => void;
  onNext: () => void;
  onClose: () => void;
  readLevels?: () => VisualLevels;
  active?: boolean;
  /** What the lyrics view needs: the track to look up and the playback clock. */
  lyrics?: { track?: LyricsTrack; readPosition: (() => number) | null };
};

const priority = Layer.update + 20;
const CONTROLS_IDLE = 5000;
const EFFECT_NAME_IDLE = 2000;
// Andrea, 14 Dec: the buttons of this screen show at the bottom, like over apps and web pages, and fade after
// this long without a press.
const HINTS_IDLE = 2500;
const fade = { duration: .55, ease: "easeInOut" } as const;
const transport = ["previous", "play", "next"] as const;

function nextOption<T extends string>(values: readonly (readonly [T, string])[], value: T): T {
  return values[(values.findIndex(([id]) => id === value) + 1) % values.length][0];
}

function WeatherSummary() {
  const place = useStore((state) => state.settings?.aster?.weatherPlace);
  const city = useStore((state) => state.settings?.aster?.weatherCity)?.trim();
  const imperial = useStore((state) => !!state.settings?.aster?.weatherImperial);
  const lang = language();
  const query = place ? weatherCoordinates(place) : city;
  const key = query ? weatherCacheKey(query, lang, imperial) : "";
  const [forecast, setForecast] = useState(() => key ? cachedForecast(key) : undefined);

  useEffect(() => {
    if (!query) return;
    let current = true;
    setForecast(cachedForecast(key));
    const refresh = () => void fetchWeatherForecast(query, lang, imperial).then((value) => {
      if (current) setForecast(value);
    }).catch(() => {});
    refresh();
    const timer = window.setInterval(refresh, WEATHER_REFRESH_MS);
    return () => { current = false; window.clearInterval(timer); };
  }, [query, key, lang, imperial]);

  if (!query || !forecast) return null;
  const { current: weather, place: name, unit } = forecast;
  const temperature = Math.round(weather.temperature_2m) + unit;
  const description = Number.isFinite(weather.weather_code) ? t(weatherConditionName(weather.weather_code)) : "";
  const label = [name, description, temperature].filter(Boolean).join(" · ");
  return <span className="np-weather" role="img" aria-label={label} title={label}>
    {description && <WeatherMark code={weather.weather_code} />}
    <b>{temperature}</b>
  </span>;
}

export function NowPlayingStage({
  title, artist, album, cover, playing, onToggle, onPrevious, onNext, onClose, readLevels, active = true, lyrics,
}: Props) {
  const [options, setOptions] = useState(readNowPlayingOptions);
  // The last effect, layout and cover size picked here are the ones the stage opens with next time.
  const remembered = useRef(true);
  useEffect(() => {
    if (remembered.current) { remembered.current = false; return; }
    saveNowPlayingOptions({ effect: options.effect, layout: options.layout, cover: options.cover });
  }, [options.effect, options.layout, options.cover]);
  const camera = 0;
  const [artTint, setArtTint] = useState<{ cover: string; color: string | null }>();
  const [controlsShown, setControlsShown] = useState(true);
  const [focused, setFocused] = useState(1);
  const [effectLabel, setEffectLabel] = useState("");
  const controlsTimer = useRef(0);
  const effectTimer = useRef(0);
  const player = useRef<HTMLDivElement>(null);
  const trackStack = useRef<HTMLDivElement>(null);
  const buttons = useRef<Array<HTMLButtonElement | null>>([]);
  const lyricsScroll = useRef<LyricsScroll>(undefined);
  const showSeconds = useStore((s) => s.settings?.aster?.showSeconds);
  const now = useClock(showSeconds ? 1000 : 5000);
  const timeFormat = useStore((state) => state.settings?.aster?.timeFormat);
  const accent = useInterfaceAccent();
  const tint = artTint?.cover === cover && artTint?.color ? artTint.color : accent;
  useEffect(() => {
    if (active) setNowPlayingPadLight(tint);
  }, [active, tint]);
  useEffect(() => {
    if (active) return () => setNowPlayingPadLight(null);
  }, [active]);
  const showLyrics = options.effect === "lyrics";
  const mediaVisible = !showLyrics && (options.layout === "standard" || options.layout === "noClock");
  const statusCentered = options.layout === "clockOnly";
  const statusVisible = !showLyrics && (options.layout === "standard" || statusCentered);
  const showControls = active && controlsShown && mediaVisible && options.controls;
  // Lyrics: the transport opens left of the cover with left/right and closes after the same idle time.
  const lyricsControls = active && controlsShown && showLyrics && options.controls;
  const [lyricsStatus, setLyricsStatus] = useState(() => { try { return localStorage.getItem("aster.lyricsStatus") !== "0"; } catch { return true; } });
  const toggleLyricsStatus = () => setLyricsStatus((shown) => {
    try { localStorage.setItem("aster.lyricsStatus", shown ? "0" : "1"); } catch { /* storage unavailable */ }
    return !shown;
  });
  const moves = [onPrevious, onToggle, onNext];
  const actionLabels = ["Previous track", playing ? "Pause playback" : "Resume playback", "Next track"];

  useEffect(() => {
    if (!cover) return;
    let current = true;
    void accentForImage(cover, true).then((color) => { if (current) setArtTint({ cover, color }); }).catch(() => {});
    return () => { current = false; };
  }, [cover]);
  useLayoutEffect(() => {
    const node = trackStack.current;
    const container = player.current;
    if (!node || !container || !mediaVisible) return;
    const fitCover = (height: number) => {
      const edge = Math.max(1, Math.round(height * 64) / 64) + "px";
      if (container.style.getPropertyValue("--np-art-size") !== edge) container.style.setProperty("--np-art-size", edge);
    };
    fitCover(node.getBoundingClientRect().height);
    const observer = new ResizeObserver(([entry]) => {
      fitCover(entry.contentRect.height);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [mediaVisible]);

  const wakeControls = useCallback(() => {
    setControlsShown(true);
    window.clearTimeout(controlsTimer.current);
    controlsTimer.current = window.setTimeout(() => {
      if (buttons.current.some((button) => button === document.activeElement)) {
        (document.activeElement as HTMLElement)?.blur();
      }
      setControlsShown(false);
    }, CONTROLS_IDLE);
  }, []);
  useEffect(() => {
    if (active) wakeControls();
    return () => {
      window.clearTimeout(controlsTimer.current);
      window.clearTimeout(effectTimer.current);
    };
  }, [active, wakeControls]);

  const [hintsShown, setHintsShown] = useState(false);
  const hintsTimer = useRef(0);
  const wakeHints = useCallback(() => {
    setHintsShown(true);
    window.clearTimeout(hintsTimer.current);
    hintsTimer.current = window.setTimeout(() => setHintsShown(false), HINTS_IDLE);
  }, []);
  useEffect(() => {
    if (active) wakeHints();
    return () => window.clearTimeout(hintsTimer.current);
  }, [active, wakeHints]);

  const cycleEffect = (step: number) => {
    const current = stageEffects.findIndex(([effect]) => effect === options.effect);
    const [effect, label] = stageEffects[(current + step + stageEffects.length) % stageEffects.length];
    setOptions((previous) => ({ ...previous, effect }));
    setEffectLabel(stageText(label));
    window.clearTimeout(effectTimer.current);
    effectTimer.current = window.setTimeout(() => setEffectLabel(""), EFFECT_NAME_IDLE);
  };

  const handle = (action: Action, repeat = false) => {
    wakeHints();
    switch (action) {
      case "b": return onClose();
      case "a":
        if (title) return (showControls || lyricsControls ? moves[focused] : onToggle)();
        return "edge";
      case "lb":
      case "rb": return repeat ? "silent" : cycleEffect(action === "lb" ? -1 : 1);
      case "lt": return repeat ? "silent" : onPrevious();
      case "rt": return repeat ? "silent" : onNext();
      case "up":
      case "down":
        // The particle camera turns only with the right stick (nowPlayingVisualInput).
        if (showLyrics) return lyricsScroll.current?.(action === "up" ? -1 : 1);
        return "silent";
      case "left":
      case "right": {
        if (!options.controls || !(mediaVisible || showLyrics)) return "silent";
        const open = showControls || lyricsControls;
        wakeControls();
        if (!open) return setFocused(1);
        const next = focused + (action === "left" ? -1 : 1);
        return next < 0 || next >= transport.length ? "edge" : setFocused(next);
      }
      case "x": if (showLyrics) return repeat ? "silent" : toggleLyricsStatus();
        return !repeat ? setOptions((previous) => ({ ...previous, layout: nextOption(layoutOptions, previous.layout) })) : "silent";
      case "y": return !repeat && !showLyrics ? setOptions((previous) => ({ ...previous, cover: nextOption(coverOptions, previous.cover) })) : "silent";
      default: return "silent";
    }
  };
  // Under the Control Center the page stays as it is and takes no input; behind a game it stops drawing.
  const covered = useSurfaceSuspended();
  const behindGame = useStore((state) => !!state.gameVeil);
  useInput(handle, priority, active && !covered);
  // X and Y change what the page shows; over the lyrics X shows or hides the clock and Y does nothing.
  const hints: Hint[] = [
    [["lb", "rb"], "Change effect"], [["lt", "rt"], "Change track"], ["a", "Select"],
    ...(showLyrics ? [["x", "Clock"] as Hint] : [["x", "Layout"] as Hint, ["y", "Cover"] as Hint]),
    ["b", "Back"],
  ];

  const transportButtons = <div className="np-stage-transport">
    {transport.map((button, index) => <button key={button} ref={(node) => { buttons.current[index] = node; }}
      className={focused === index && (showControls || lyricsControls) ? "is-focused" : ""}
      type="button" data-transport={button} disabled={!title} aria-label={t(actionLabels[index])}
      onFocus={() => { setFocused(index); wakeControls(); }}
      onPointerMove={(event) => { if (event.pointerType === "mouse" && (event.movementX || event.movementY)) { setFocused(index); wakeControls(); } }}
      onClick={() => { setFocused(index); wakeControls(); moves[index](); }}>
      <MusicTransportIcon name={button === "play" && playing ? "pause" : button} />
    </button>)}
  </div>;
  const artwork = options.cover !== "hidden" && (options.title || (options.artist && !!(artist || album)));
  // The lyrics page's clock follows the title's line wherever the title row ends up.
  const lyricsClock = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!showLyrics || !lyricsStatus) return;
    const place = () => {
      const clock = lyricsClock.current;
      const stage = clock?.closest<HTMLElement>(".np-stage");
      const titleLine = stage?.querySelector<HTMLElement>(".np-lyrics-heading h1");
      if (!clock || !stage || !titleLine) return;
      const s = stage.getBoundingClientRect(), r = titleLine.getBoundingClientRect();
      clock.style.setProperty("--np-title-y", `${r.top - s.top + r.height / 2}px`);
    };
    place();
    const frame = requestAnimationFrame(place);
    const heading = lyricsClock.current?.closest(".np-stage")?.querySelector(".np-lyrics-header");
    const watch = new ResizeObserver(place);
    if (heading) watch.observe(heading);
    addEventListener("resize", place);
    return () => { cancelAnimationFrame(frame); watch.disconnect(); removeEventListener("resize", place); };
  }, [showLyrics, lyricsStatus, title, artist]);
  const style = { "--np-album-tint": tint } as CSSProperties;
  return <motion.section className="np-stage" role="dialog" aria-modal="true" aria-label={stageText("Now playing")} style={style}
    data-effect={options.effect} data-layout={options.layout} data-cover={options.cover} data-artwork={artwork}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
    <NowPlayingVisuals mode={options.effect} cover={cover} tint={tint} playing={playing && active && !behindGame} camera={camera} readLevels={readLevels} />
    <AnimatePresence initial={false}>
      {showLyrics && <motion.div className="np-lyrics-layer" key="lyrics"
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
        <NowPlayingLyrics track={lyrics?.track} title={title} artist={artist} cover={cover} active={active} playing={playing}
          readPosition={lyrics?.readPosition ?? null} scrollRef={lyricsScroll}
          transport={options.controls ? transportButtons : undefined} transportShown={lyricsControls} />
      </motion.div>}
      {showLyrics && lyricsStatus && <motion.div className="np-status is-lyrics" key="clock-lyrics" ref={lyricsClock}
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
        <time dateTime={now.toISOString()}>{timeText(now, timeFormat, showSeconds)}</time>
        <WeatherSummary />
      </motion.div>}
      {statusVisible && (options.clock || options.weather) && <motion.div className={`np-status${statusCentered ? " is-centered" : ""}`} key={statusCentered ? "clock-center" : "clock-corner"}
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
        {options.clock && <time dateTime={now.toISOString()}>{timeText(now, timeFormat, showSeconds)}</time>}
        {options.weather && <WeatherSummary />}
      </motion.div>}
      {mediaVisible && <motion.div className="np-stage-player" key="media" ref={player}
        onPointerEnter={(event) => { if (event.pointerType === "mouse" && !showControls) wakeControls(); }}
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
        <div className="np-stage-cover" aria-hidden="true">
          <svg viewBox="0 0 64 64" fill="none"><circle cx="32" cy="32" r="24" fill="currentColor" opacity=".26" />
            <circle cx="32" cy="32" r="17" stroke="currentColor" opacity=".65" /><circle cx="32" cy="32" r="5" fill="currentColor" /></svg>
          {cover && <Img srcs={[cover]} />}
        </div>
        <div className="np-stage-track" ref={trackStack}>
          <div className="np-stage-info">
            {options.title && <h1>{title || t("Choose a track to play")}</h1>}
            {options.artist && artist && <p className="np-stage-artist">{artist}</p>}
            {options.artist && album && <p className="np-stage-album">{album}</p>}
          </div>
          {options.controls && <div className="np-stage-controls" data-shown={showControls} inert={!showControls}
            aria-hidden={!showControls}>
            <div className="np-stage-controls-clip">
              {transportButtons}
            </div>
          </div>}
        </div>
      </motion.div>}
      {hintsShown && <motion.div className="np-stage-hints" key="hints"
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: .3, ease: "easeInOut" }}>
        <ScopedHintBar items={hints} onAction={(action) => { handle(action); }} />
      </motion.div>}
      {effectLabel && <motion.div className="np-effect-label" key="effect-name" role="status"
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>{effectLabel}</motion.div>}
    </AnimatePresence>
  </motion.section>;
}
