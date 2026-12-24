import { conversionEnd, directDuration, directSeekable } from "../cinemaDuration";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { CinemaBitmapCaptions } from "./CinemaBitmapCaptions";
import { CinemaTextCaptions } from "./CinemaTextCaptions";
import { createPortal } from "react-dom";
import { api } from "../api";
import { patchAster } from "../aster";
import { publicText } from "../asterApi";
import { audioOrCaptionLanguage, automaticCaptions, orderSubtitleTracks, captionAutoMode, captionBackgrounds, captionColors, captionDelayStep, captionDelayText, captionEdges, captionFonts, captionPositions, captionSizes, captionText, prepareCaptionCue, cinemaCaptions, cinemaCaptionStyle, clampCaptionDelay, playbackLanguageName } from "../cinemaPlayback";
import { extractCinemaSubtitle, playCinemaConversion, probeCinemaTracks, supportsCinemaConversion, type CinemaAudioTrack, type CinemaEncoder, type CinemaSubtitleTrack } from "../cinemaTranscode";
import { cinemaDownloadJobs, useCinemaFullscreen } from "../cinemaState";
import { useHints, type Hint } from "../components/Hints";
import { MusicTransportIcon } from "../components/MusicTransportIcon";
import { useShortcutIcons } from "../components/ShortcutGlyph";
import { locale, t } from "../i18n";
import { Layer, useInput, useRightStick } from "../input";
import { cinemaText as c } from "../locales/cinema";
import { toast, useStore } from "../store";
import { safeMediaUrl, saveResumeTime, type Subtitle } from "../stremio";
import "./cinema-captions.css";
import "./cinema-player.css";
import { isTauri } from "../api";
import { useCinemaEngine } from "../cinemaEngine";
import { cinemaMpvMock } from "../cinemaMpv";
import { MpvPlayback } from "./MpvPlayback";
import { CinemaLoadingError, CinemaLoadingScreen, type LoadingSample } from "./CinemaLoadingScreen";
import { CinemaOptions, type CinemaOption, type CinemaOptionSection } from "./CinemaOptions";

export type CinemaArtwork = { background?: string; poster?: string; logo?: string; local?: { background?: string; poster?: string; logo?: string } | null };
export type CinemaPlaying = { id: string; name: string; url: string; at: number; subtitles: Subtitle[]; youtube?: string;
  source?: "direct" | "torrent" | "file"; artwork?: CinemaArtwork; preferConversion?: boolean; durationHint?: number;
  torrentJobId?: string; openingSample?: LoadingSample };
type PlayerProps = {
  data: CinemaPlaying;
  active: boolean;
  onClose: () => void;
  onProgress: (position: number, duration: number) => void;
  nextEpisode?: () => void;
  seekSeconds: number;
  shoulderSeekSeconds?: number;
  onRetry?: () => void;
};

export const playerPriority = Layer.page + 1;
/** The options panel sits over the player's own controls. */
export const optionsPriority = Layer.page + 2;
const controlsIdleMs = 4000;

/** «Skip 10 s»: what the arrows and the bumpers do, with the user's own intervals. */
export function seekHints(seekSeconds: number, shoulderSeekSeconds?: number): Hint[] {
  const number = new Intl.NumberFormat(locale());
  const shoulder = shoulderSeekSeconds || seekSeconds;
  return [["dpadx", c("Skip {n} seconds", { n: number.format(seekSeconds) })], [["lb", "rb"], c("Skip {n} seconds", { n: number.format(shoulder) })]];
}

/** Subtitle choices for the options (Off is put first by the caller): the preferred language's tracks, then the rest. */
export function subtitleChoiceOrder<T extends { id: string; language?: string }>(items: T[], preferred: string) {
  return orderSubtitleTracks(items, preferred, (item) => item.language);
}

function preferredLanguageFirst<T extends { id: string }>(items: T[], language: string, languageOf: (index: number) => string | undefined) {
  const preferred = audioOrCaptionLanguage(language);
  if (!preferred || preferred === "original") return items;
  const preferredItems: T[] = [];
  const otherItems: T[] = [];
  for (const item of items) {
    const group = audioOrCaptionLanguage(languageOf(Number(item.id))) === preferred ? preferredItems : otherItems;
    group.push(item);
  }
  return [...preferredItems, ...otherItems];
}

function playbackTime(seconds: number) {
  const whole = Math.floor(Math.max(0, Number.isFinite(seconds) ? seconds : 0));
  const hours = Math.floor(whole / 3600);
  const mins = Math.floor(whole / 60) % 60;
  const secs = String(whole % 60).padStart(2, "0");
  return hours ? `${hours}:${String(mins).padStart(2, "0")}:${secs}` : `${mins}:${secs}`;
}

export function PlaybackShell({ title, children, dock, busy, hidden, transport, enter = true }: {
  title: string;
  children: ReactNode;
  dock?: ReactNode;
  busy?: boolean;
  hidden?: boolean;
  transport?: boolean;
  /** The usual screen entrance; off when the player takes over from the loading screen, which looks the same. */
  enter?: boolean;
}) {
  // The options' row icons come from a catalogue loaded on demand: fetched with the player, so they are there on the panel's first frame.
  useShortcutIcons(true);
  useCinemaFullscreen(true);

  const overlay = <section className={`aster-streaming-player is-expanded cinema-player${enter ? " aster-screen-enter" : ""}`} aria-label={title}
    aria-busy={busy || undefined} data-controls-hidden={hidden || undefined} tabIndex={-1}>
    <div className="cinema-player-screen">{children}</div>
    {transport && <div className="cinema-player-overlay-title" aria-hidden={hidden || undefined}><strong>{title}</strong></div>}
    {dock && <div className={transport ? "cinema-player-dock is-transport" : "cinema-player-dock"} inert={hidden}>{dock}</div>}
  </section>;
  // Where it goes is decided once: switching between in place and the portal on a later render would mount the
  // player anew (a black frame while its fade starts over), as when the screen opens in the same commit as `.app`.
  const [shell] = useState(() => document.querySelector(".app"));
  return shell ? createPortal(overlay, shell) : overlay;
}

/** The transport row: play/pause, elapsed, the bar, remaining. Driven by the buttons, never focused: no ring. */
export function PlaybackTransport({ playing, ended, nextEpisode, elapsed, duration, onToggle, onSeek, label }: {
  playing: boolean; ended: boolean; nextEpisode: boolean; elapsed: number; duration: number;
  onToggle: () => void; onSeek: (time: number) => void; label: string;
}) {
  return <div className="cinema-player-timeline">
    <button type="button" tabIndex={-1} className="cinema-player-button cinema-player-play" aria-label={label} title={label}
      onMouseDown={(event) => event.preventDefault()} onClick={onToggle}>
      <MusicTransportIcon name={ended && nextEpisode ? "next" : playing ? "pause" : "play"} />
    </button>
    <span>{playbackTime(elapsed)}</span>
    <input type="range" tabIndex={-1} data-aster-navigation="" min={0} max={duration || 1} step="any" value={Math.min(duration, elapsed)}
      disabled={!duration} aria-label={t("Playback progress")} onMouseUp={(event) => event.currentTarget.blur()}
      onChange={(event) => onSeek(event.currentTarget.valueAsNumber)} />
    <span>{duration > 0 ? `-${playbackTime(Math.ceil(duration - elapsed))}` : "–:––"}</span>
  </div>;
}

/** Before the player: the torrent engine looks for the source and fills the first pieces. */
export function CinemaLoading({ title, artwork, active, onClose, error, sample, onRetry }: {
  title: string;
  artwork?: CinemaArtwork;
  active: boolean;
  onClose: () => void;
  error?: string;
  sample?: LoadingSample;
  /** Kept for callers: the phase is read from `sample`. */
  message?: string;
  onRetry?: () => void;
}) {
  const retry = error && onRetry;
  useInput((action) => action === "b" ? onClose() : action === "a" && retry ? retry() : "silent", playerPriority, active);
  // While it opens, no hints at all: B still goes back.
  useHints(error ? [...(retry ? [["a", "Retry"] as Hint] : []), ["b", "Back"]] : [], playerPriority, active);

  // Only the opening screen's own fade: no scale entrance, so nothing on it moves after the first frame.
  return <PlaybackShell title={title} busy={!error} enter={false} dock={retry && <div className="cinema-player-pending-tools">
    <button type="button" className="aster-small-button" onClick={retry}>{c("Retry")}</button>
  </div>}>
    {error ? <CinemaLoadingError title={title} artwork={artwork} message={error} />
      : <CinemaLoadingScreen kind="stream" title={title} artwork={artwork} sample={sample} />}
  </PlaybackShell>;
}

/**
 * A completed download can be resolved to a local file for mpv. Active torrents use
 * the WebView-only cinema-media protocol and still go straight to the web player.
 */
function mpvCanOpen(data: CinemaPlaying) {
  if (data.source === "file") return !!data.torrentJobId;
  if (data.torrentJobId || data.source === "torrent") return false;
  try {
    const url = new URL(data.url);
    return (url.protocol === "http:" || url.protocol === "https:") && !url.hostname.toLowerCase().endsWith(".localhost");
  } catch {
    return false;
  }
}

export function CinemaPlayer(props: PlayerProps) {
  const engine = useCinemaEngine().engine;
  // The native engine plays every format; if it can't start, this stream falls back to the web engine.
  const [fallback, setFallback] = useState("");
  const youtube = props.data.youtube;
  if (youtube && /^[\w-]{11}$/.test(youtube)) {
    return <YoutubePlayback key={youtube} id={youtube} title={props.data.name} active={props.active} onClose={props.onClose} />;
  }
  if ((isTauri || cinemaMpvMock) && engine === "mpv" && fallback !== props.data.url && mpvCanOpen(props.data)) {
    return <MpvPlayback key={props.data.url} {...props} onUnavailable={() => setFallback(props.data.url)} />;
  }
  return <NativePlayback {...props} />;
}

function YoutubePlayback({ id, title, active, onClose }: {
  id: string;
  title: string;
  active: boolean;
  onClose: () => void;
}) {
  const [loading, setLoading] = useState(true);
  const [loadingGone, setLoadingGone] = useState(false);
  const frame = useRef<HTMLIFrameElement>(null);
  const embedOrigin = "https://www.youtube-nocookie.com";
  // Once it plays on YouTube the embedded copy stops: both played at once.
  const [opened, setOpened] = useState(false);
  const open = () => { setOpened(true); setLoading(false); void api.openUrl(`https://www.youtube.com/watch?v=${id}`); };
  useEffect(() => {
    if (!loading) {
      const fade = window.setTimeout(() => setLoadingGone(true), matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : 360);
      return () => window.clearTimeout(fade);
    }
    const player = frame.current?.contentWindow;
    if (!player) return;
    let playing = false;
    const notify = (data: object) => player.postMessage(JSON.stringify(data), embedOrigin);
    const onMessage = (event: MessageEvent) => {
      if (event.source !== player || event.origin !== embedOrigin || typeof event.data !== "string") return;
      let data;
      try { data = JSON.parse(event.data); } catch { return; }
      if (data?.event === "onReady") {
        for (const name of ["onStateChange", "onAutoplayBlocked", "onError"]) {
          notify({ event: "command", func: "addEventListener", args: [name] });
        }
      }
      if (data?.event === "onAutoplayBlocked" || data?.event === "onError") setLoading(false);
      const state = data?.event === "onStateChange" ? data.info : data?.info?.playerState;
      if (typeof state === "number") playing = state === 1;
      if (playing && typeof data?.info?.currentTime === "number" && data.info.currentTime > .04) setLoading(false);
    };
    window.addEventListener("message", onMessage);
    const listen = () => notify({ event: "listening", id: 1, channel: "widget" });
    listen();
    const heartbeat = window.setInterval(listen, 500);
    // A blocked or unresponsive embed still offers its own controls and the external link.
    const revealControls = window.setTimeout(() => setLoading(false), 10_000);
    return () => {
      window.removeEventListener("message", onMessage);
      window.clearInterval(heartbeat);
      window.clearTimeout(revealControls);
    };
  }, [loading]);
  useInput((action) => {
    if (action === "b") return onClose();
    if (action === "a") return open();
    return "silent";
  }, playerPriority, active);
  useHints([["a", c("Open on YouTube")], ["b", "Back"]], playerPriority, active);

  return <PlaybackShell title={title} busy={loading} dock={<div className="cinema-player-pending-tools">
    <strong className="cinema-player-title">{title}</strong>
    <button type="button" className="btn cinema-youtube-link" onClick={open}>{c("Open on YouTube")}</button>
  </div>}>
    {!opened && <iframe ref={frame} className="cinema-player-youtube"
      src={`${embedOrigin}/embed/${id}?autoplay=1&playsinline=1&enablejsapi=1&origin=${encodeURIComponent(location.origin)}`} title={title}
      allow="autoplay; encrypted-media; picture-in-picture; fullscreen" allowFullScreen />}
    {!loadingGone && !opened && <CinemaLoadingScreen kind="file" title={title} leaving={!loading} />}
  </PlaybackShell>;
}

type BrowserAudioTrack = { id: string; label: string; language: string; enabled: boolean };
type BrowserAudioTracks = ArrayLike<BrowserAudioTrack> & EventTarget;
const videoAudioTracks = (video: HTMLVideoElement | null) =>
  (video as (HTMLVideoElement & { audioTracks?: BrowserAudioTracks }) | null)?.audioTracks;

function audioTrackLabel(language: string, name: string, index: number) {
  const tag = language && !/^(und|zxx|unknown)$/i.test(language) ? playbackLanguageName(language) : "";
  const title = name?.trim() ?? "";
  const descriptive = /^(?:sound|audio|core media audio|iso media file produced by google inc\.)\s*handler$/i.test(title) ? "" : title;
  if (tag && descriptive && tag.toLocaleLowerCase() !== descriptive.toLocaleLowerCase()) return `${tag} · ${descriptive}`;
  return tag || descriptive || `${t("Audio")} ${index + 1}`;
}

const mediaProblems = {
  network: "The stream could not be read",
  decode: "The video or audio could not be decoded",
  unsupported: "Could not start this stream",
  timeout: "The video did not start in time",
} as const;
type MediaProblem = keyof typeof mediaProblems;

function NativePlayback({ data, active, onClose, onProgress, nextEpisode, seekSeconds, shoulderSeekSeconds, onRetry }: PlayerProps) {
  const video = useRef<HTMLVideoElement>(null);
  const [playing, setPlaying] = useState(false);
  const [waiting, setWaiting] = useState(true);
  const [firstFrame, setFirstFrame] = useState(false);
  const [enteredMovie, setEnteredMovie] = useState(false);
  const [openingGone, setOpeningGone] = useState(false);
  useEffect(() => {
    if (!enteredMovie) return;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) { setOpeningGone(true); return; }
    const timer = window.setTimeout(() => setOpeningGone(true), 360);
    return () => window.clearTimeout(timer);
  }, [enteredMovie]);
  const still = useRef<HTMLCanvasElement>(null);
  const [preservingFrame, setPreservingFrame] = useState(false);
  const previewTime = useRef<number | null>(null);
  const seekTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(seekTimer.current), []);
  const [failure, setFailure] = useState<MediaProblem>();
  const failed = useRef(false);
  const [attempt, setAttempt] = useState(0);
  const playbackGeneration = useRef(0);
  const reportedFrame = useRef(-1);
  const restartAt = useRef(data.at);
  const canConvert = supportsCinemaConversion(data.url, data.torrentJobId);
  const [conversionAt, setConversionAt] = useState<number | null>(() => {
    const hevc = canConvert && MediaSource.isTypeSupported('video/mp4; codecs="hvc1.1.6.L120.B0"');
    return data.preferConversion && canConvert && !hevc ? data.at : null;
  });
  const conversionMode = useRef<"copy" | "aac" | CinemaEncoder>("copy");
  const conversionAtRef = useRef(conversionAt);
  const conversionAudio = useRef<number | undefined>(undefined);
  const requestedAudio = useRef<number | undefined>(undefined);
  const keepAudioPaused = useRef(false);
  const [options, setOptions] = useState(false);
  const probe = useRef<{ key: string; result: ReturnType<typeof probeCinemaTracks> } | null>(null);
  const shouldProbe = canConvert && (!!data.torrentJobId || !data.url?.startsWith("https://") || options || conversionAt != null);
  const [sourceAudio, setSourceAudio] = useState<CinemaAudioTrack[]>([]);
  const [sourceSubtitles, setSourceSubtitles] = useState<CinemaSubtitleTrack[]>([]);
  useEffect(() => {
    let present = true;
    const key = JSON.stringify([data.torrentJobId, data.url]);
    if (probe.current?.key !== key) {
      setSourceAudio([]);
      setSourceSubtitles([]);
    }
    if (shouldProbe) {
      const source = data.torrentJobId ? { jobId: data.torrentJobId } : { url: data.url };
      if (probe.current?.key !== key) probe.current = { key, result: probeCinemaTracks(source) };
      void probe.current.result.then(tracks => {
        if (!present || !tracks) return;
        setSourceAudio(Array.isArray(tracks) ? tracks : tracks.audio);
        if (!Array.isArray(tracks)) {
          setSourceSubtitles(tracks.subtitles);
          if (tracks.duration && Number.isFinite(tracks.duration) && tracks.duration > 0) {
            // A slow probe can arrive after the browser reported a short conversion.
            probedDuration.current = tracks.duration;
            if (conversionAtRef.current != null && playingDuration.current &&
                conversionEnd(playingDuration.current, tracks.duration, undefined) === "partial") {
              earlyEnd.current = playingDuration.current;
            }
            playingDuration.current = tracks.duration;
            setDuration(tracks.duration);
          }
        }
      }).catch(() => {});
    }
    return () => { present = false; };
  }, [shouldProbe, data.torrentJobId, data.url]);
  const playingDuration = useRef<number | undefined>(undefined);
  /* Andrea, 19 Dec: a stream whose conversion stopped early (the file still arriving) left the bar on
     the converted length, 4:26 of a 50-minute video. The length read from the file itself wins, and
     playback goes on from where the conversion stopped. */
  const probedDuration = useRef<number | undefined>(undefined);
  const earlyEnd = useRef<number | undefined>(undefined);
  const retryAt = useRef<number | undefined>(undefined);
  const offset = conversionAt ?? 0;
  const [ended, setEnded] = useState(false);
  const [elapsed, setElapsed] = useState(data.at);
  const [duration, setDuration] = useState(conversionAt == null ? 0 : data.durationHint ?? 0);
  const [controlsVisible, setControlsVisible] = useState(true);
  const controlsTimer = useRef<number | undefined>(undefined);
  const controlsHidden = firstFrame && !waiting && !preservingFrame && playing && !options && !failure && !controlsVisible;
  const showControls = () => {
    window.clearTimeout(controlsTimer.current);
    setControlsVisible(true);
    if (!active || !firstFrame || waiting || preservingFrame || !playing || options || failure) return;
    controlsTimer.current = window.setTimeout(() => {
      const focus = document.activeElement;
      if (focus instanceof HTMLElement && focus.closest(".cinema-player-dock")) {
        focus.closest<HTMLElement>(".cinema-player")?.focus({ preventScroll: true });
      }
      setControlsVisible(false);
    }, controlsIdleMs);
  };
  useEffect(() => {
    showControls();
    if (!active) return;
    const wake = (event: PointerEvent) => {
      if (event.type !== "pointermove" || event.pointerType === "mouse" && (event.movementX || event.movementY)) showControls();
    };
    window.addEventListener("pointermove", wake, { passive: true });
    window.addEventListener("pointerdown", wake, { passive: true });
    window.addEventListener("pointerup", wake, { passive: true });
    return () => {
      window.clearTimeout(controlsTimer.current);
      window.removeEventListener("pointermove", wake);
      window.removeEventListener("pointerdown", wake);
      window.removeEventListener("pointerup", wake);
    };
  }, [active, firstFrame, waiting, preservingFrame, playing, options, failure]);
  const [volume, setVolume] = useState(1);
  const changeVolume = (percent: number) => {
    const element = video.current;
    if (!element) return;
    element.muted = false;
    element.volume = Math.max(0, Math.min(100, percent)) / 100;
  };
  const adjustVolume = (direction: -1 | 1) => {
    const element = video.current;
    if (element) changeVolume(Math.round(element.volume * 20 + direction) * 5);
  };
  const saved = useStore((state) => state.settings?.aster?.cinemaCaptions);
  const prefs = cinemaCaptions(saved);
  const [optionsAt, setOptionsAt] = useState<string>();
  const fail = (problem: MediaProblem, detail?: string) => {
    if (failed.current) return;
    failed.current = true;
    video.current?.pause();
    setFailure(problem);
    setWaiting(false);
    setPlaying(false);
    setOptions(false);
    api.log("warn", `Cinema playback ${problem} (${data.source ?? "direct"}; ${video.current?.readyState ?? 0}${detail ? `; ${detail}` : ""})`);
  };
  const showFrame = () => {
    if (reportedFrame.current !== attempt) {
      reportedFrame.current = attempt;
      api.log("info", `Cinema first frame (${data.source ?? "direct"}; ${video.current?.readyState ?? 0}${conversionAt == null ? "" : "; converted"})`);
    }
    setFirstFrame(true);
    setEnteredMovie(true);
    if (seekTimer.current === undefined) {
      previewTime.current = null;
      setPreservingFrame(false);
      setWaiting(false);
    }
  };
  // A stream can land a little before the resume point, or never get there: the film then played under the
  // opening screen until the time limit called it a failure. Once it has run for a second, it is shown.
  const runningFrom = useRef<{ attempt: number; time: number } | undefined>(undefined);
  const showIfRunning = () => {
    const element = video.current;
    if (enteredMovie || firstFrame || failed.current || !element || element.paused || element.seeking || element.readyState < 2 || !element.videoWidth) {
      runningFrom.current = undefined;
      return;
    }
    const from = runningFrom.current;
    if (!from || from.attempt !== attempt || element.currentTime < from.time) runningFrom.current = { attempt, time: element.currentTime };
    else if (element.currentTime - from.time >= 1) {
      api.log("info", "Cinema shown by its running clock");
      showFrame();
    }
  };
  const isCurrentFrame = (element: HTMLVideoElement, time: number) => {
    if (video.current !== element || attempt !== playbackGeneration.current || element.seeking || !element.videoWidth || failed.current) return false;
    const resume = restartAt.current;
    return conversionAt != null || enteredMovie || resume <= 0 || resume >= element.duration || time >= resume - .3;
  };
  useEffect(() => {
    const element = video.current;
    if (!element || !element.requestVideoFrameCallback) return;
    let callback = element.requestVideoFrameCallback(function frameReady(_now, frame) {
      if (video.current !== element || attempt !== playbackGeneration.current || failed.current) return;
      if (isCurrentFrame(element, frame.mediaTime)) showFrame();
      else callback = element.requestVideoFrameCallback(frameReady);
    });
    return () => element.cancelVideoFrameCallback(callback);
  }, [attempt]);
  useEffect(() => {
    if (firstFrame || failure) return;
    const deadline = window.setTimeout(() => conversionAt != null ? recoverConversion("timeout") : fail("timeout"), conversionAt != null ? data.torrentJobId ? 175_000 : 35_000 : data.torrentJobId ? 90_000 : 35_000);
    return () => window.clearTimeout(deadline);
  }, [attempt, firstFrame, failure, conversionAt, data.torrentJobId]);
  useEffect(() => {
    const element = video.current;
    if (!element || conversionAt == null || failure) return;
    const input = data.torrentJobId ? { jobId: data.torrentJobId, start: conversionAt } : { url: data.url, start: conversionAt };
    const mode = conversionMode.current;
    const copyVideo = mode === "copy" || mode === "aac";
    let active = true;
    let stop: (() => void) | undefined;
    const launch = async () => {
      const metadata = !copyVideo ? await probe.current?.result.catch(() => undefined) : undefined;
      if (!active) return;
      stop = playCinemaConversion(element, {
        ...input, audioTrack: conversionAudio.current, copyVideo, copyAudio: mode === "copy",
        encoder: copyVideo ? undefined : mode as CinemaEncoder,
        hdr: metadata && !Array.isArray(metadata) ? metadata.hdr ?? undefined : undefined,
      }, (error) => recoverConversion(error === "cinema-transcode-timeout" ? "timeout" : "decode", error), (length) => {
        if (!active || attempt !== playbackGeneration.current) return;
        const full = conversionAt + length;
        const known = probedDuration.current ?? data.durationHint;
        const outcome = conversionEnd(full, probedDuration.current, data.durationHint, retryAt.current);
        if (outcome === "stalled") return fail("network");
        if (outcome === "partial" && known) {
          earlyEnd.current = full;
          api.log("info", `Cinema conversion stopped early (${Math.round(full)} of ${Math.round(known)} s)`);
          return;
        }
        earlyEnd.current = undefined;
        playingDuration.current = full;
        setDuration(full);
      });
    };
    void launch();
    return () => { active = false; stop?.(); };
  }, [attempt, conversionAt, data.url, data.torrentJobId, failure]);
  const [embeddedCaptions, setEmbeddedCaptions] = useState<TextTrack[]>([]);
  useEffect(() => {
    const element = video.current;
    const list = element?.textTracks;
    if (!element || !list) return;
    const refresh = () => {
      const external = element.querySelector<HTMLTrackElement>("track[data-external-subtitle]")?.track;
      const tracks = Array.from(list).filter((track) => track !== external && ["captions", "subtitles"].includes(track.kind));
      setEmbeddedCaptions((previous) => previous.length === tracks.length && previous.every((track, index) => track === tracks[index]) ? previous : tracks);
    };
    refresh();
    element.addEventListener("loadedmetadata", refresh);
    list.addEventListener("addtrack", refresh);
    list.addEventListener("removetrack", refresh);
    return () => {
      element.removeEventListener("loadedmetadata", refresh);
      list.removeEventListener("addtrack", refresh);
      list.removeEventListener("removetrack", refresh);
    };
  }, [attempt, conversionAt]);
  const captions = useMemo(() => {
    const groups = new Map<string, { id: string; lang: string; embedded?: TextTrack; native?: CinemaSubtitleTrack; urls: string[] }>();
    function group(language: string) {
      const lang = audioOrCaptionLanguage(language) || "und";
      const result = groups.get(lang) ?? { id: lang, lang, urls: [] };
      groups.set(lang, result);
      return result;
    }
    for (const track of embeddedCaptions) group(track.language || track.label).embedded ??= track;
    for (const track of sourceSubtitles) {
      const primary = group(track.language);
      if (!primary.native && !(primary.embedded && track.bitmap)) primary.native = track;
      else {
        const id = `${primary.lang}:embedded:${track.ordinal}`;
        groups.set(id, { id, lang: primary.lang, native: track, urls: [] });
      }
    }
    for (const track of data.subtitles) {
      const url = safeMediaUrl(track?.url);
      if (!url) continue;
      const urls = group(track.lang).urls;
      if (!urls.includes(url)) urls.push(url);
    }
    return [...groups.values()];
  }, [data.subtitles, embeddedCaptions, sourceSubtitles]);
  // Subtitles start off; whether they turn on by themselves is decided once the audio tracks are known (below).
  const [captionLanguage, setCaptionLanguage] = useState("");
  const caption = captions.find(({ id }) => id === captionLanguage);
  // One fixed place for subtitles, from the user's setting: the controls showing or hiding never move them.
  const captionLayout = useRef({ position: prefs.position, size: prefs.size });
  const applyCaption = (cue: TextTrackCue) => {
    if (cue instanceof VTTCue) prepareCaptionCue(cue, captionLayout.current.position, captionLayout.current.size);
  };
  useLayoutEffect(() => {
    captionLayout.current = { position: prefs.position, size: prefs.size };
    for (const track of Array.from(video.current?.textTracks ?? [])) {
      if (track.mode === "disabled") continue;
      for (const cue of Array.from(track.cues ?? [])) {
        if (!(cue instanceof VTTCue)) continue;
        const previousLine = cue.line;
        applyCaption(cue);
        if (cue.line !== previousLine && Array.from(track.activeCues ?? []).includes(cue)) {
          // Blink caches the painted box of an active cue, including during pause.
          track.removeCue(cue);
          track.addCue(cue);
        }
      }
    }
  }, [prefs.position, prefs.size, enteredMovie]);

  useEffect(() => {
    const embedded = caption?.embedded;
    for (const track of embeddedCaptions) if (track !== embedded) track.mode = "disabled";
    if (!embedded) return;
    for (const cue of Array.from(embedded.cues ?? [])) {
      applyCaption(cue);
    }
    const prepare = () => Array.from(embedded.activeCues ?? []).forEach(cue => {
      applyCaption(cue);
    });
    // Kept "hidden": Chromium keeps the time, CinemaTextCaptions draws the lines.
    embedded.mode = "hidden";
    embedded.addEventListener("cuechange", prepare);
    return () => embedded.removeEventListener("cuechange", prepare);
  }, [embeddedCaptions, caption]);
  const [captionDelay, setCaptionDelay] = useState(prefs.delay);
  const [captionRaw, setCaptionRaw] = useState("");
  const extractedCaption = useRef<{ key: string; text: string }>(undefined);
  const [captionUrl, setCaptionUrl] = useState("");
  const externalCaption = useRef<HTMLTrackElement>(null);
  const [externalTrack, setExternalTrack] = useState<TextTrack | null>(null);
  useLayoutEffect(() => { setExternalTrack(captionUrl ? externalCaption.current?.track ?? null : null); }, [captionUrl]);
  useEffect(() => {
    const element = externalCaption.current;
    if (!element) return;
    const normalize = (cues: TextTrackCueList | null) => {
      for (const cue of Array.from(cues ?? [])) {
        applyCaption(cue);
      }
    };
    const loaded = () => normalize(element.track.cues);
    const changed = () => normalize(element.track.activeCues);
    loaded();
    element.addEventListener("load", loaded);
    element.track.addEventListener("cuechange", changed);
    return () => {
      element.removeEventListener("load", loaded);
      element.track.removeEventListener("cuechange", changed);
    };
  }, [captionUrl]);

  const seen = useRef(0);

  const [audio, setAudio] = useState<{ selected: string; choices: { id: string; label: string }[] }>({ selected: "", choices: [] });
  const refreshAudio = () => {
    const browser = Array.from(videoAudioTracks(video.current) ?? []);
    const available = sourceAudio.length ? sourceAudio : browser.map(track => ({ language: track.language, title: track.label }));
    const nativeIndex = browser.findIndex(track => track.enabled);
    const selected = String(conversionAtRef.current != null ? conversionAudio.current ?? 0 : Math.max(0, nativeIndex));
    const labels = available.map((track, index) => [audioTrackLabel(track.language, track.title, index), sourceAudio[index]?.codec, sourceAudio[index]?.layout].filter(Boolean).join(" · "));
    const choices = preferredLanguageFirst(labels.map((label, index) => ({
      id: String(index),
      label: labels.indexOf(label) === labels.lastIndexOf(label) ? label : `${label} · ${index + 1}`,
    })), prefs.audio, (index) => available[index]?.language);
    setAudio((previous) => previous.selected === selected && previous.choices.length === choices.length
      && previous.choices.every((choice, index) => choice.id === choices[index].id && choice.label === choices[index].label) ? previous : { selected, choices });
  };
  const activateAudio = (index: number) => {
    const element = video.current;
    if (!element) return;
    const tracks = Array.from(videoAudioTracks(element) ?? []);
    if (conversionAtRef.current == null && tracks[index] && (!sourceAudio.length || tracks.length === sourceAudio.length)) {
      if (!tracks[index].enabled) {
        tracks[index].enabled = true;
        tracks.forEach((track, i) => { if (i !== index && track.enabled) track.enabled = false; });
      }
      refreshAudio();
      return;
    }
    if (!canConvert || !sourceAudio[index] || index === (conversionAudio.current ?? 0) && conversionAtRef.current != null) return;
    keepAudioPaused.current = firstFrame && element.paused;
    conversionAudio.current = index;
    startConversion(firstFrame ? offset + element.currentTime : conversionAtRef.current ?? restartAt.current);
    refreshAudio();
  };
  const preferAudio = () => {
    const choices = sourceAudio.length ? sourceAudio : Array.from(videoAudioTracks(video.current) ?? []);
    const index = requestedAudio.current ?? (prefs.audio !== "original" ?
      choices.findIndex(track => audioOrCaptionLanguage(track.language) === audioOrCaptionLanguage(prefs.audio)) :
      conversionAtRef.current != null ? sourceAudio.findIndex(track => track.default) : -1);
    if (index >= 0) activateAudio(index);
  };
  useEffect(() => {
    const tracks = videoAudioTracks(video.current);
    tracks?.addEventListener("addtrack", preferAudio);
    for (const event of ["addtrack", "removetrack", "change"]) tracks?.addEventListener(event, refreshAudio);
    preferAudio();
    refreshAudio();
    return () => {
      tracks?.removeEventListener("addtrack", preferAudio);
      for (const event of ["addtrack", "removetrack", "change"]) tracks?.removeEventListener(event, refreshAudio);
    };
  }, [prefs.audio, attempt, sourceAudio]);
  const selectAudio = (id: string) => {
    const index = Number(id);
    if (!Number.isInteger(index) || index < 0 || index >= audio.choices.length) return;
    requestedAudio.current = index;
    activateAudio(index);
  };
  // Subtitles on by themselves: "always", or "foreign" when no audio track speaks the preferred language. Decided
  // once per film, when the audio tracks are known (the probe, or at the latest the first frame).
  const captionsDecided = useRef(false);
  useEffect(() => {
    if (captionsDecided.current) return;
    const mode = captionAutoMode(saved);
    if (mode === "off") { captionsDecided.current = true; return; }
    const browser = Array.from(videoAudioTracks(video.current) ?? []);
    const languages = sourceAudio.length ? sourceAudio.map((track) => track.language) : browser.map((track) => track.language);
    if (mode === "foreign" && !sourceAudio.length && !enteredMovie) return;
    captionsDecided.current = true;
    if (automaticCaptions(saved, languages)) setCaptionLanguage(audioOrCaptionLanguage(prefs.language));
  }, [saved, sourceAudio, enteredMovie]); // eslint-disable-line react-hooks/exhaustive-deps
  // The same subtitle keeps its text when the list of tracks is rebuilt (a probe, a new embedded track).
  const captionKey = caption ? JSON.stringify([caption.id, caption.native?.ordinal, caption.native?.bitmap, caption.urls, !!caption.embedded]) : "";
  useEffect(() => {
    let alive = true;
    setCaptionRaw("");
    if (!caption || caption.embedded || caption.native?.bitmap) return;
    void (async () => {
      // Every source that fails is noted in the log; the player goes on without subtitles, no notice on screen.
      const problems: string[] = [];
      if (caption.native) {
        const input = data.torrentJobId ? { jobId: data.torrentJobId } : { url: data.url };
        const key = `${data.torrentJobId ?? data.url}:${caption.native.ordinal}`;
        let raw = extractedCaption.current?.key === key ? extractedCaption.current.text : "";
        if (!raw) raw = await extractCinemaSubtitle(input, caption.native.ordinal).catch((error) => {
          problems.push(`embedded #${caption.native!.ordinal} (${caption.native!.format ?? "text"}): ${String(error).slice(0, 160)}`);
          return "";
        });
        if (!alive) return;
        const text = raw && captionText(raw);
        if (text) {
          extractedCaption.current = { key, text };
          setCaptionRaw(text);
          return;
        }
        if (raw) problems.push(`embedded #${caption.native.ordinal}: not a text subtitle format`);
      }
      for (const url of caption.urls) {
        let host = "";
        try { host = new URL(url).host; } catch { /* safeMediaUrl already checked it. */ }
        const content = await publicText(url).catch((error) => { problems.push(`add-on ${host}: ${String(error).slice(0, 120)}`); return ""; });
        if (!alive) return;
        const text = typeof content === "string" && content && captionText(content);
        if (text) { setCaptionRaw(text); return; }
        if (content) problems.push(`add-on ${host}: not SRT, WebVTT or ASS (${content.length} characters)`);
      }
      if (!caption.native && !caption.urls.length) problems.push("no source");
      api.log("info", `Cinema subtitles unavailable (${caption.lang}; ${data.source ?? "direct"}): ${problems.join("; ")}`);
      setCaptionLanguage("");
    })();
    return () => { alive = false; };
  }, [captionKey, data.torrentJobId, data.url]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const content = captionRaw && captionText(captionRaw, captionDelay - offset);
    if (!content) { setCaptionUrl(""); return; }
    const object = URL.createObjectURL(new Blob([content], { type: "text/vtt" }));
    setCaptionUrl(object);
    return () => URL.revokeObjectURL(object);
  }, [captionRaw, captionDelay, offset]);
  const adjustCaptionDelay = (direction: -1 | 1) => setCaptionDelay((current) => clampCaptionDelay(current + direction * captionDelayStep));
  const saveProgress = () => {
    const el = video.current;
    const end = playingDuration.current ?? data.durationHint;
    if (!enteredMovie || !el || !end) return;
    const time = Math.min(end, previewTime.current ?? offset + el.currentTime);
    saveResumeTime(data.id, time, end);
    onProgress(time, end);
  };
  const resetPlayback = () => {
    failed.current = false;
    setFailure(undefined);
    setPlaying(enteredMovie && !keepAudioPaused.current);
    setWaiting(true);
    setFirstFrame(false);
    setEnded(false);
    setAttempt(++playbackGeneration.current);
  };
  const holdFrame = () => {
    const element = video.current;
    const canvas = still.current;
    if (!enteredMovie || !element || !canvas || previewTime.current != null || element.readyState < 2 || !element.videoWidth) return;
    const drawing = canvas.getContext("2d");
    if (!drawing) return;
    canvas.width = element.videoWidth;
    canvas.height = element.videoHeight;
    drawing.drawImage(element, 0, 0);
    setPreservingFrame(true);
  };
  const startConversion = (time: number, continuing = false) => {
    retryAt.current = continuing ? time : undefined;
    earlyEnd.current = undefined;
    holdFrame();
    window.clearTimeout(seekTimer.current);
    seekTimer.current = undefined;
    if (enteredMovie) previewTime.current = time;
    conversionAtRef.current = time;
    setConversionAt(time);
    setElapsed(time);
    setDuration(playingDuration.current ?? data.durationHint ?? 0);
    resetPlayback();
  };
  const recoverConversion = (problem: MediaProblem, detail?: string) => {
    const time = conversionAtRef.current;
    if (attempt !== playbackGeneration.current) return;
    if (time == null || conversionMode.current === "compatibility") return fail(problem, detail);
    if (conversionMode.current === "copy") {
      conversionMode.current = "aac";
    } else if (conversionMode.current === "aac") {
      const av1 = ["08", "10"].some(depth => MediaSource.isTypeSupported(`video/mp4; codecs="av01.0.13M.${depth}, mp4a.40.2"`));
      conversionMode.current = av1 ? "hardware-av1" : "hardware-avc";
    } else if (conversionMode.current === "hardware-av1") {
      conversionMode.current = "hardware-avc";
    } else if (conversionMode.current === "hardware-avc") {
      conversionMode.current = "software-avc";
    } else {
      conversionMode.current = "compatibility";
    }
    const element = video.current;
    api.log("info", `Cinema stream-copy playback recovery (${conversionMode.current})`);
    startConversion(time + (firstFrame ? element?.currentTime ?? 0 : 0));
  };
  const retry = async () => {
    if (onRetry) {
      saveProgress();
      const hasTransfer = data.torrentJobId && (await cinemaDownloadJobs().catch(() => [])).some((job) =>
        job.id === data.torrentJobId && job.status !== "error" && (job.streamable || job.status === "complete"));
      if (!hasTransfer) { onRetry(); return; }
    }
    const current = video.current?.currentTime;
    if (firstFrame && current && Number.isFinite(current)) restartAt.current = offset + current;
    if (conversionAt != null) startConversion(firstFrame ? restartAt.current : conversionAt);
    else resetPlayback();
  };
  const seekTo = (time: number) => {
    const el = video.current;
    if (!el || !Number.isFinite(time)) return;
    const end = conversionAt == null ? probedDuration.current ?? directDuration(el.duration) : playingDuration.current ?? data.durationHint;
    const target = Math.max(0, Math.min(time, end ?? time));
    if (conversionAt == null && !directSeekable(el, target)) return;
    showControls();
    if (enteredMovie) setOpeningGone(true);
    holdFrame();
    window.clearTimeout(seekTimer.current);
    seekTimer.current = undefined;
    previewTime.current = target;
    setElapsed(target);
    if (conversionAt != null && !Array.from({ length: el.buffered.length }, (_, i) => i)
      .some((i) => target - offset >= el.buffered.start(i) && target - offset <= el.buffered.end(i))) {
      if (firstFrame) keepAudioPaused.current = el.paused;
      // As in Stremio Plus, commit the latest target after a short quiet period.
      seekTimer.current = window.setTimeout(() => startConversion(target), 300);
      return;
    }
    if (el.currentTime !== target - offset || el.seeking) el.currentTime = target - offset;
    else { previewTime.current = null; setPreservingFrame(false); }
  };
  const seek = (delta: number) => seekTo((previewTime.current ?? offset + (video.current?.currentTime ?? 0)) + delta);
  const toggle = () => {
    const el = video.current;
    if (failure || !el) return;
    if (enteredMovie && !firstFrame && conversionAt != null) {
      keepAudioPaused.current = !keepAudioPaused.current;
      setPlaying(!keepAudioPaused.current);
      if (!keepAudioPaused.current) void el.play().catch(() => {});
      else el.pause();
      return;
    }
    if (el.paused) void el.play().catch((error: DOMException) => {
      if (error.name === "NotSupportedError") fail("unsupported");
      else if (error.name !== "AbortError" && error.name !== "NotAllowedError") fail("network");
    });
    else el.pause();
  };
  const savePrefs = (update: Partial<typeof prefs>) => void patchAster({ cinemaCaptions: { ...(useStore.getState().settings?.aster?.cinemaCaptions ?? {}), ...update } })
    .catch(() => toast(t("Could not save settings"), "warn"));
  type AppearanceKey = "size" | "font" | "color" | "edge" | "background";
  const captionAppearance = <K extends AppearanceKey>(key: K, icon: string, label: string, values: readonly (typeof prefs)[K][], display: (value: (typeof prefs)[K]) => string): CinemaOption => ({
    kind: "choice", id: `caption-${key}`, icon, label: c(label), selected: String(prefs[key]), preview: true,
    choices: values.map((value) => ({ id: String(value), label: display(value) })),
    choose: (id) => {
      const value = values.find((candidate) => String(candidate) === id);
      if (value !== undefined) savePrefs({ [key]: value });
    },
  });
  const appearanceOf = (option: string, id: string) => {
    const key = option.replace("caption-", "") as AppearanceKey;
    const values: Record<AppearanceKey, readonly unknown[]> = { size: captionSizes, font: captionFonts, color: captionColors, edge: captionEdges, background: captionBackgrounds };
    const value = values[key]?.find((candidate) => String(candidate) === id);
    return value === undefined ? {} : { [key]: value };
  };
  const preferredCaption = audioOrCaptionLanguage(prefs.language);
  const subtitleChoices = subtitleChoiceOrder(captions.map(({ id, lang, native }) => {
    const label = lang === "und" && native && !native.title ? `${t("Subtitles")} ${native.ordinal + 1}`
      : native ? audioTrackLabel(lang, native.title, native.ordinal) : playbackLanguageName(lang);
    return { id, language: lang, label: native?.format ? `${label} · ${native.format}` : label };
  }), preferredCaption);
  const percentFormat = new Intl.NumberFormat(locale(), { style: "percent" });
  const percent = (number: number) => percentFormat.format(number / 100);
  const number = new Intl.NumberFormat(locale());
  // Audio first, then subtitles. The look of the subtitles (font, colour, edge, background) lives in Settings;
  // here only what changes from film to film: the track, its timing, position and size.
  const sections: CinemaOptionSection[] = [
    { id: "audio", title: t("Audio"), options: [
      ...(audio.choices.length ? [{ kind: "choice" as const, id: "audio", icon: "headphones", label: c("Audio track"), title: t("Audio"), selected: audio.selected,
        choices: audio.choices.map(({ id, label }) => ({ id, label })), choose: selectAudio }] : []),
      { kind: "slider", id: "volume", icon: "volume", label: t("Volume"), value: volume * 100, maximum: 100,
        valueLabel: percent(volume * 100), adjust: adjustVolume, set: changeVolume },
    ] },
    { id: "subtitles", title: t("Subtitles"), options: [
      { kind: "choice", id: "subtitles", icon: "subtitles", label: c("Subtitle track"), title: t("Subtitles"), selected: caption?.id ?? "off",
        choices: [{ id: "off", label: c("Subtitles off") }, ...subtitleChoices], choose: (id) => setCaptionLanguage(id === "off" ? "" : id) },
      ...(caption && !caption.embedded ? [{ kind: "adjust" as const, id: "delay", icon: "clock", label: c("Subtitle delay"), value: captionDelayText(captionDelay),
        adjust: adjustCaptionDelay }] : []),
      { kind: "choice", id: "caption-position", icon: "arrows-vertical", label: c("Subtitle position"), selected: String(prefs.position),
        choices: [...new Set([...captionPositions, prefs.position])].sort((x, y) => x - y)
          .map((value) => ({ id: String(value), label: c("{n}% from the bottom", { n: number.format(value) }) })),
        choose: (id) => savePrefs({ position: Number(id) }) },
      captionAppearance("size", "text-size", "Subtitle size", captionSizes, percent),
    ] },
  ];
  const close = () => { saveProgress(); onClose(); };
  const openOptions = (at?: string) => { setOptionsAt(at); setOptions(true); };
  const closeOptions = () => setOptions(false);
  useRightStick(direction => {
    showControls();
    seek(direction === "left" ? -seekSeconds : seekSeconds);
  }, playerPriority, active && enteredMovie && !controlsHidden && !failure && !options && duration > 0, "seek");

  useInput((action) => {
    if (failure) return action === "b" ? close() : action === "a" ? void retry() : "silent";
    if (!enteredMovie) return action === "b" ? close() : "silent";
    // Andrea, 14 Dec: B closes the progress bar when it is on screen over a playing film; only with the bar
    // already gone does it close the video.
    if (action === "b" && !options && controlsVisible && firstFrame && !waiting && !preservingFrame && playing) {
      window.clearTimeout(controlsTimer.current);
      const focus = document.activeElement;
      if (focus instanceof HTMLElement && focus.closest(".cinema-player-dock")) {
        focus.closest<HTMLElement>(".cinema-player")?.focus({ preventScroll: true });
      }
      setControlsVisible(false);
      return;
    }
    showControls();
    if (options) return "silent";
    if (action === "b") return close();
    if (action === "menu") return openOptions();
    if (action === "a") return ended && nextEpisode ? nextEpisode() : toggle();
    if (action === "left" || action === "right") return seek(action === "left" ? -seekSeconds : seekSeconds);
    if (action === "lb" || action === "rb") {
      const step = shoulderSeekSeconds || seekSeconds;
      return seek(action === "lb" ? -step : step);
    }
    return "silent";
  }, playerPriority, active);
  const hints: Hint[] = failure ? [["a", "Retry"], ["b", "Back"]] : !enteredMovie ? []
    : [["a", ended && nextEpisode ? "Next episode" : playing ? "Pause" : "Resume"], ...seekHints(seekSeconds, shoulderSeekSeconds),
      ["menu", "Options"], ["b", "Back"]];
  useHints(hints, playerPriority, active && !options);

  const updatingTime = () => {
    const el = video.current;
    if (!el) return;
    if (reportedFrame.current !== attempt && !el.requestVideoFrameCallback && el.currentTime > 0 && el.readyState >= 2 &&
        isCurrentFrame(el, el.currentTime)) showFrame();
    if (previewTime.current == null) setElapsed(offset + el.currentTime);
    const now = Date.now();
    if (now - seen.current > 4000) {
      saveProgress();
      seen.current = now;
    }
  };
  const updateDuration = () => {
    if (conversionAt != null) return;
    const total = probedDuration.current ?? directDuration(video.current?.duration, data.durationHint);
    if (!total) return;
    playingDuration.current = total;
    setDuration(total);
  };
  const playLabel = ended && nextEpisode ? t("Next episode") : t(playing ? "Pause" : "Resume");

  const captionStyle = cinemaCaptionStyle(prefs);
  // Taking over from the loading screen of a stream: the same screen goes on, no entrance.
  // Only a stream takes over from the loading screen before the player; a file fades in on Aster with the popcorn.
  const continued = !!data.torrentJobId && data.source !== "file";
  return <PlaybackShell title={data.name} busy={(!firstFrame || waiting) && !failure} hidden={controlsHidden} transport={enteredMovie && !failure}
    enter={false}
    dock={failure ? <div className="cinema-player-pending-tools">
      <span className="cinema-player-title">{c(mediaProblems[failure])}</span>
      <button type="button" className="aster-small-button" onClick={retry}>{c("Retry")}</button>
    </div> : enteredMovie ? <PlaybackTransport playing={playing} ended={ended} nextEpisode={!!nextEpisode} elapsed={elapsed} duration={duration}
      label={playLabel} onToggle={ended && nextEpisode ? nextEpisode : toggle} onSeek={seekTo} /> : undefined}>
    <video key={attempt} className="aster-native-video" src={conversionAt == null ? data.url : undefined} data-transcoded={conversionAt != null || undefined} style={captionStyle} ref={video} playsInline autoPlay={!keepAudioPaused.current} preload="auto"
      onLoadedMetadata={() => {
        const end = video.current?.duration ?? 0;
        // The first-frame gate must not wait for a resume position outside
        // the stream's seekable window. No seeked event is guaranteed there.
        if (conversionAt == null && video.current && restartAt.current > 0 &&
            !directSeekable(video.current, restartAt.current)) restartAt.current = 0;
        if (conversionAt == null && restartAt.current > 0 && (!Number.isFinite(end) || restartAt.current < end)) seekTo(restartAt.current);
        else setElapsed(previewTime.current ?? offset);
        if (video.current) {
          video.current.volume = volume;
        }
        updateDuration();
        preferAudio();
        refreshAudio();
      }}
      onLoadedData={(event) => {
        const element = event.currentTarget;
        if (!element.requestVideoFrameCallback && isCurrentFrame(element, element.currentTime)) showFrame();
      }}
      onVolumeChange={(event) => { setVolume(event.currentTarget.volume); }}
      onDurationChange={updateDuration}
      onCanPlay={() => setWaiting(false)} onPlaying={() => setWaiting(false)}
      onWaiting={() => { if (!video.current?.paused) setWaiting(true); }}
      onPlay={() => { keepAudioPaused.current = false; setPlaying(true); setEnded(false); }}
      onPause={() => { setWaiting(false); setPlaying(false); saveProgress(); }} onSeeked={(event) => {
        const el = event.currentTarget;
        if (seekTimer.current != null || el.seeking) return;
        if (previewTime.current != null && Math.abs(offset + el.currentTime - previewTime.current) > .3) {
          if (conversionAt != null || Number.isFinite(el.duration)) return;
          setElapsed(el.currentTime);
        }
        previewTime.current = null;
        setPreservingFrame(false);
        saveProgress();
      }}
      onError={(event) => {
        const element = event.currentTarget;
        if (attempt !== playbackGeneration.current || element !== video.current) return;
        const error = element.error;
        const code = error?.code;
        const message = error?.message;
        if (!failed.current && conversionAtRef.current == null && canConvert && (code === 3 || code === 4)) {
          api.log("info", "Cinema opening the internal decoder");
          startConversion(firstFrame ? element.currentTime : restartAt.current);
          return;
        }
        const detail = message?.match(/\b(?:DEMUXER_ERROR|PIPELINE_ERROR|MEDIA_ERR)_[A-Z_]+\b/)?.[0];
        const problem = code === 4 ? "unsupported" : code === 3 ? "decode" : "network";
        if (conversionAtRef.current != null) recoverConversion(problem, detail);
        else fail(problem, detail);
      }}
      onTimeUpdate={() => { showIfRunning(); updatingTime(); }} onEnded={() => {
        const reached = offset + (video.current?.currentTime ?? 0);
        if (conversionAt != null && earlyEnd.current != null && reached >= earlyEnd.current - 2) return startConversion(earlyEnd.current, true);
        saveProgress(); setWaiting(false); setEnded(true); setPlaying(false);
      }}>
      {caption && !caption.embedded && captionUrl && <track ref={externalCaption} data-external-subtitle key={captionUrl} kind="subtitles" src={captionUrl} srcLang={caption.lang} />}
    </video>
    {enteredMovie && !failure && <CinemaTextCaptions video={video} position={prefs.position} style={captionStyle}
      track={caption?.embedded ?? (caption && !caption.native?.bitmap ? externalTrack : null)} />}
    <canvas className="cinema-seek-still" ref={still} hidden={!preservingFrame || !!failure} aria-hidden="true" />
    {enteredMovie && !failure && !caption?.embedded && caption?.native?.bitmap &&
      <CinemaBitmapCaptions key={`${data.torrentJobId ?? data.url}:${caption.native.ordinal}`} video={video}
        jobId={data.torrentJobId} url={data.url} ordinal={caption.native.ordinal} time={elapsed - captionDelay}
        position={prefs.position} onError={(reason) => { api.log("info", `Cinema bitmap subtitles unavailable (${caption.lang}): ${reason}`); setCaptionLanguage(""); }} />}
    {failure ? <CinemaLoadingError title={data.name} artwork={data.artwork} message={c(mediaProblems[failure])}
      detail={data.source !== "file" && (failure === "unsupported" || failure === "decode") ? <span>{c("Go back to choose another source")}</span> : undefined} />
      : !openingGone && <CinemaLoadingScreen kind={data.source === "file" ? "file" : "stream"} title={data.name} artwork={data.artwork}
        jobId={data.torrentJobId} sample={data.openingSample} leaving={enteredMovie} continued={continued}
        phase={c(waiting ? "Opening stream" : "Waiting for the first video frame")} />}
    {enteredMovie && waiting && !preservingFrame && !failure && <span className="cinema-player-buffering" role="status">{c("Buffering")}</span>}
    {options && <CinemaOptions sections={sections} priority={optionsPriority} active={active} onClose={closeOptions} initial={optionsAt}
      preview={(option, choice) => option.startsWith("caption-") && option !== "caption-position"
        ? <div className="cinema-player-caption-preview" style={cinemaCaptionStyle({ ...prefs, ...appearanceOf(option, choice) })}>
          <span className="cinema-caption-sample">{c("Subtitle preview")}</span>
        </div> : null} />}
  </PlaybackShell>;
}
