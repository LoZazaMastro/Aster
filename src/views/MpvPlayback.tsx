import { dialogueSample } from "../subtitleSync";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api, isTauri } from "../api";
import { languageCodeVariants } from "../languageCodes";
import { patchAster } from "../aster";
import { audioOrCaptionLanguage, automaticCaptions, captionPositions, preferredLanguageCode, captionSizes, cinemaCaptions, playbackLanguageName } from "../cinemaPlayback";
import { audioDelayStep, mpvOptions, saveCinemaEngine, useCinemaEngine, type CinemaEngineSettings } from "../cinemaEngine";
import { cinemaMpvTarget } from "../cinemaState";
import { createResumeWriter } from "../stremio";
import { command, destroy, getText, init, listenEvents, observeProperties, setProperty, type MpvObservableProperty } from "../cinemaMpv";
import { useHints, type Hint } from "../components/Hints";
import { t, locale } from "../i18n";
import { useInput, useRightStick } from "../input";
import { cinemaText as c } from "../locales/cinema";
import { toast, useStore } from "../store";
import { optionsPriority, PlaybackShell, PlaybackTransport, playerPriority, seekHints, subtitleChoiceOrder, type CinemaPlaying } from "./CinemaPlayer";
import { CinemaLoadingError, CinemaLoadingScreen } from "./CinemaLoadingScreen";
import { CinemaOptions, type CinemaOptionSection } from "./CinemaOptions";

/**
 * Stremio playback through libmpv, drawn by mpv under a transparent WebView: every container and codec,
 * HDR, bitstream to an AV receiver, ASS/PGS subtitles. The Aster controls stay on top, in the WebView.
 * If mpv can't start (libraries missing, GPU refusal), `onUnavailable` hands over to the web engine.
 */
type Props = {
  data: CinemaPlaying;
  active: boolean;
  onClose: () => void;
  onProgress: (position: number, duration: number) => void;
  nextEpisode?: () => void;
  seekSeconds: number;
  shoulderSeekSeconds?: number;
  onUnavailable: (reason: string) => void;
};

const OBSERVED = [
  ["pause", "flag"],
  ["time-pos", "double", "none"],
  ["duration", "double", "none"],
  ["paused-for-cache", "flag"],
  ["seeking", "flag"],
  ["eof-reached", "flag", "none"],
  ["track-list", "node", "none"],
  ["sub-start", "double", "none"],
  ["secondary-sub-start", "double", "none"],
  ["volume", "double"],
  ["current-ao", "string", "none"],
  ["vo-configured", "flag"],
  ["video-out-params/w", "int64", "none"],
] as const satisfies MpvObservableProperty[];

type MpvTrack = { id: number; type: "video" | "audio" | "sub"; lang?: string; title?: string; codec?: string; selected?: boolean;
  "demux-channel-count"?: number; "audio-channels"?: number; external?: boolean; default?: boolean; forced?: boolean; commentary?: boolean; "main-selection"?: number };
type MpvAudioRecovery = { alive: boolean; attempted: boolean; pending?: Promise<void>; confirmation?: number };
const hasAudioDevice = (output: unknown) => typeof output === "string" && !!output.trim() && output !== "null";
const pcmOutput = (format: unknown, rate: unknown) => typeof format === "string" && /^(?:u8|s16|s32|s64|float|double)p?$/i.test(format)
  && typeof rate === "string" && Number.isFinite(Number(rate)) && Number(rate) > 0;
function preferredMpvAudioId(tracks: MpvTrack[], preference: string) {
  const audio = tracks.filter((track) => track?.type === "audio" && Number.isSafeInteger(track.id) && track.id > 0);
  const language = audioOrCaptionLanguage(preference);
  const preferred = language ? audio.filter((track) => audioOrCaptionLanguage(track.lang) === language) : [];
  const choices = preferred.length ? preferred : audio;
  return (choices.find((track) => track.default) ?? choices[0])?.id;
}
const idleMs = 4000;
let previousMpvSession = Promise.resolve();

const channelName = (count?: number) => !count ? "" : count === 1 ? "Mono" : count === 2 ? "Stereo" : count === 6 ? "5.1" : count === 8 ? "7.1" : `${count} ch`;
const codecName = (codec?: string) => ({ truehd: "Dolby TrueHD", eac3: "Dolby Digital Plus", ac3: "Dolby Digital", dts: "DTS", "dts-hd": "DTS-HD",
  aac: "AAC", opus: "Opus", flac: "FLAC", mp3: "MP3", subrip: "SRT", ass: "ASS", hdmv_pgs_subtitle: "PGS", dvd_subtitle: "VobSub", mov_text: "Testo" } as Record<string, string>)[codec ?? ""] ?? codec?.toUpperCase() ?? "";

function trackLabel(track: MpvTrack, index: number) {
  const language = track.lang && !/^(und|zxx)$/i.test(track.lang) ? playbackLanguageName(track.lang) : "";
  const parts = [language || track.title || `${t(track.type === "sub" ? "Subtitles" : "Audio")} ${index + 1}`];
  if (language && track.title && track.title.toLocaleLowerCase() !== language.toLocaleLowerCase() && !(track.forced && /^forced$/i.test(track.title))) parts.push(track.title);
  const codec = codecName(track.codec);
  if (codec) parts.push(codec);
  if (track.type === "audio") parts.push(channelName(track["demux-channel-count"] ?? track["audio-channels"]));
  if (track.forced) parts.push(c("Forced"));
  return parts.filter(Boolean).join(" · ");
}

/** Where mpv puts the bottom of the subtitles: the user's place, fixed, whatever the controls do. */
function subtitlePlacement(position: number) {
  return { "sub-margin-y": "0", "sub-pos": String(Math.round(100 - Math.max(0, Math.min(60, position)))) };
}

/** What mpv is really doing with the picture and the sound, read back from mpv itself. */
const DIAGNOSTIC = ["current-vo", "current-gpu-context", "hwdec-current", "video-sync", "display-sync-active", "interpolation", "tscale",
  "display-fps", "estimated-display-fps", "container-fps", "estimated-vf-fps", "mistimed-frame-count", "frame-drop-count",
  "current-ao", "audio-device", "audio-exclusive", "audio-spdif", "audio-params/format", "audio-out-params/format",
  "audio-out-params/samplerate", "audio-out-params/hr-channels"];

/**
 * One line in aster.log ("Cinema mpv state (…)") with the active values, and a warning when a setting the user turned
 * on is not in effect: smooth motion needs mpv's display sync (display fps known, vo=gpu/gpu-next), exclusive audio
 * needs the WASAPI output (another output means WASAPI refused it and mpv fell back to a shared one).
 */
async function logMpvState(reason: string, engine: CinemaEngineSettings) {
  const values = await Promise.all(DIAGNOSTIC.map(async (name) => [name, await getText(name)] as const));
  const state = Object.fromEntries(values);
  const line = `Cinema mpv state (${reason}): ` + values.map(([name, value]) => `${name}=${value ?? "n/a"}`).join(" ");
  api.log("info", line);
  if (import.meta.env.DEV) console.info(line);
  const warn = (message: string) => { api.log("warn", message); if (import.meta.env.DEV) console.warn(message); };
  if (engine.smoothMotion && state["display-sync-active"] !== "yes")
    warn(`Cinema mpv smooth motion requested but display sync is not active (video-sync=${state["video-sync"]}, display-fps=${state["display-fps"] ?? "unknown"}, vo=${state["current-vo"]}): no interpolation`);
  if (engine.smoothMotion && state["interpolation"] !== "yes") warn("Cinema mpv smooth motion requested but interpolation is off");
  if (engine.exclusive && state["current-ao"] && state["current-ao"] !== "wasapi")
    warn(`Cinema mpv exclusive audio requested but the output is ${state["current-ao"]}: WASAPI refused it`);
  return state;
}

export function MpvPlayback({ data, active, onClose, onProgress, nextEpisode, seekSeconds, shoulderSeekSeconds, onUnavailable }: Props) {
  const engine = useCinemaEngine();
  const saved = useStore((state) => state.settings?.aster?.cinemaCaptions);
  const captions = cinemaCaptions(saved);
  const [ready, setReady] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [started, setStarted] = useState(false);
  const [paused, setPaused] = useState(false);
  const [buffering, setBuffering] = useState(true);
  const [elapsed, setElapsed] = useState(data.at);
  const [duration, setDuration] = useState(data.durationHint ?? 0);
  const [ended, setEnded] = useState(false);
  const [tracks, setTracks] = useState<MpvTrack[]>([]);
  const [volume, setVolume] = useState(100);
  const [audioOutput, setAudioOutput] = useState<string | null>(null);
  const audioRecovery = useRef<MpvAudioRecovery | null>(null);
  const requestedAudio = useRef<string | null>(null);
  const [manualDelay, setManualDelay] = useState<number | undefined>(captions.delay || undefined);
  const [automaticDelay, setAutomaticDelay] = useState<{ key: string; delay: number; speed: number }>();
  const captionSample = useRef<ReturnType<typeof dialogueSample> | null>(null);
  const subtitleWrites = useRef(Promise.resolve());
  const queueSubtitleWrite = (write: () => Promise<unknown>) => {
    subtitleWrites.current = subtitleWrites.current.then(write).then(() => {}, () => {});
  };
  const [failure, setFailure] = useState("");
  const [options, setOptions] = useState(false);
  const [hidden, setHidden] = useState(false);
  const lastInput = useRef(Date.now());
  const progress = useRef({ time: data.at, duration: data.durationHint ?? 0, saved: 0, presentedTime: false });
  const pendingSeek = useRef({ seconds: 0, timer: 0, hold: 0 });
  const shownTime = useRef(data.at);
  useEffect(() => () => window.clearTimeout(pendingSeek.current.timer), []);
  const unavailable = useRef(onUnavailable);
  unavailable.current = onUnavailable;
  const startedRef = useRef(false);
  const [videoOut, setVideoOut] = useState(false);

  // The page shows through to mpv's picture: the app and the player turn transparent while it plays.
  // Keep the opaque loading screen until mpv has presented a frame below the WebView.
  const seeThrough = started && videoOut;
  useLayoutEffect(() => {
    if (!seeThrough) return;
    document.documentElement.classList.add("aster-mpv-active");
    return () => document.documentElement.classList.remove("aster-mpv-active");
  }, [seeThrough]);

  // Start mpv once per stream; settings changed during playback are applied live below.
  useEffect(() => {
    const local = data.source === "file";
    const openedAt = performance.now();
    const localProgressLimit = 7_000;
    let phase = "resolve-source";
    let advancedAt = openedAt;
    let localWatch = 0;
    let resumeWatch = 0;
    let resumeRetried = false;
    let seeking = false;
    let alive = true;
    const audio: MpvAudioRecovery = { alive: true, attempted: false };
    audioRecovery.current = audio;
    let initialized = false;
    let fileLoaded = false;
    let restarted = false;
    let lastPosition: number | undefined;
    let clockAdvanced = false;
    let clockSteps = 0;
    let lastClockProbe = 0;
    let runFrom: number | undefined;
    let checking = false;
    let checkAgain = false;
    const stops: (() => void)[] = [];
    let releaseSession: (() => void) | undefined;
    const mark = (next: string) => {
      phase = next;
      advancedAt = performance.now();
    };
    const report = (outcome: string) => {
      api.log("info", `Cinema mpv startup source=${local ? "file" : "online"} phase=${phase} elapsed_ms=${Math.round(performance.now() - openedAt)} loaded=${fileLoaded} restarted=${restarted} clock=${clockAdvanced} seeking=${seeking} keyframe_retry=${resumeRetried} outcome=${outcome}`);
    };
    const giveUp = (reason: string) => {
      if (!alive || startedRef.current) return;
      alive = false;
      window.clearTimeout(deadline);
      window.clearTimeout(localWatch);
      window.clearTimeout(resumeWatch);
      report(reason);
      unavailable.current(reason);
    };
    const deadline = window.setTimeout(() => giveUp("mpv-first-frame-timeout"), 35_000);
    const checkLocalProgress = () => {
      const remaining = localProgressLimit - (performance.now() - advancedAt);
      if (remaining <= 0) giveUp("mpv-local-startup-stalled");
      else localWatch = window.setTimeout(checkLocalProgress, Math.ceil(remaining));
    };
    if (local) localWatch = window.setTimeout(checkLocalProgress, localProgressLimit);
    const reveal = async () => {
      if (!alive || !fileLoaded || seeking || !(restarted || clockAdvanced) || startedRef.current) return;
      if (checking) { checkAgain = true; return; }
      checking = true;
      const [width, track, output] = await Promise.all([getText("video-out-params/w"), getText("vid"), getText("vo-configured")]);
      checking = false;
      if (!alive || seeking) return;
      const videoPresented = Number(width) > 0 && (output === "yes" || output === "true");
      if (!videoPresented && track !== "no") {
        if (checkAgain) { checkAgain = false; void reveal(); }
        return;
      }
      setVideoOut(videoPresented);
      startedRef.current = true;
      window.clearTimeout(deadline);
      window.clearTimeout(localWatch);
      window.clearTimeout(resumeWatch);
      setStarted(true);
      report("presented");
      api.log("info", `Cinema mpv first playback frame (${videoPresented ? "picture" : "audio only"})`);
    };
    // The film is running but mpv never confirmed its picture: the opening screen stayed over it until the
    // 35-second limit called it a failure. A clock that has gone on for a second and a half is proof enough.
    const revealRunning = () => {
      if (!alive || startedRef.current) return;
      setVideoOut(true);
      startedRef.current = true;
      window.clearTimeout(deadline);
      window.clearTimeout(localWatch);
      window.clearTimeout(resumeWatch);
      setBuffering(false);
      setStarted(true);
      report("presented-by-clock");
    };
    const retryResume = async () => {
      if (!alive || startedRef.current || resumeRetried) return;
      // Some local files stay in the precise initial seek. Retry once at a nearby keyframe.
      const state = seeking ? "yes" : await getText("seeking");
      if (!alive || startedRef.current || clockAdvanced || (state !== "yes" && state !== "true")) return;
      resumeRetried = true;
      mark("retry-resume-keyframe");
      await command("seek", [Math.floor(data.at), "absolute+keyframes"]).catch(() => {});
    };
    // Every spelling of the preferred audio language ("it", "ita"…): tracks are tagged either way.
    const audioLanguages = captions.audio === "original" ? [] : languageCodeVariants(preferredLanguageCode(captions.audio));
    const start = async () => {
      const target = isTauri ? await cinemaMpvTarget(local ? data.torrentJobId : undefined) : null;
      if (!alive) return;
      if (isTauri && !target?.wid) { giveUp("mpv-target-unavailable"); return; }
      const source = local ? target?.file : data.url;
      if (!source) { giveUp("mpv-local-file-unavailable"); return; }
      // File validation can wait for disk I/O. Reserve mpv only once the source is ready.
      mark("wait-previous-session");
      const previous = previousMpvSession;
      previousMpvSession = new Promise<void>((resolve) => { releaseSession = resolve; });
      await previous;
      if (!alive) return;
      // No preferred subtitle language for mpv to pick on its own: whether subtitles start on is decided below,
      // from the user's automatic-subtitles setting and the audio tracks of this film.
      const options: Record<string, string> = { ...mpvOptions(engine, { size: captions.size, delay: captions.delay, languages: [], audioLanguages }), ...subtitlePlacement(captions.position), sid: "no", "secondary-sid": "no", "secondary-sub-visibility": "no" };
      if (target) options.wid = target.wid;
      if (local) {
        options.cache = "auto";
        options["demuxer-readahead-secs"] = "3";
        options["demuxer-max-bytes"] = "128MiB";
        options["cache-secs"] = "3";
        options["access-references"] = "no";
        options["autoload-files"] = "no";
      }
      mark("init");
      await init({ initialOptions: options, observedProperties: OBSERVED });
      initialized = true;
      if (!alive) return;
      mark("subscribe");
      stops.push(await observeProperties(OBSERVED, ({ name, data: value }) => {
        if (!alive) return;
        if (name === "pause") setPaused(!!value);
        else if (name === "time-pos" && typeof value === "number") {
          if (!startedRef.current && Number.isFinite(value) && value >= 0) {
            const step = lastPosition === undefined ? 0 : value - lastPosition;
            if (runFrom === undefined || step < 0 || step > .5) runFrom = value;
            else if (fileLoaded && value - runFrom >= 1.5) revealRunning();
            if (step < 0 || step > 1.5 || seeking) clockSteps = 0;
            else if (step > 0) clockSteps++;
            if (clockSteps >= 2 && !clockAdvanced) {
              clockAdvanced = true;
              advancedAt = performance.now();
            }
            const now = performance.now();
            if (step > 0 && clockAdvanced && !seeking && now - lastClockProbe >= 250) {
              lastClockProbe = now;
              void reveal();
            }
            lastPosition = value;
          }
          // While a seek just asked for is on its way, the bar keeps the position it was moved to.
          // The player reports the position at every frame: the bar and the clock only need it
          // four times a second, so the whole player is not drawn again sixty times a second.
          if (performance.now() >= pendingSeek.current.hold && Math.abs(value - shownTime.current) >= .25) {
            shownTime.current = value;
            setElapsed(value);
          }
          progress.current.time = value;
          progress.current.presentedTime = startedRef.current && Number.isFinite(value) && value >= 0;
        } else if (name === "duration" && typeof value === "number" && value > 0) { setDuration(value); progress.current.duration = value; }
        else if (name === "seeking") {
          seeking = !!value;
          if (seeking) captionSample.current?.seek();
          setBuffering(seeking);
          if (!seeking) void reveal();
        }
        else if (name === "paused-for-cache") setBuffering(!!value);
        else if (name === "eof-reached") setEnded(!!value);
        else if (name === "track-list") setTracks(Array.isArray(value) ? value as MpvTrack[] : []);
        else if ((name === "sub-start" || name === "secondary-sub-start") && typeof value === "number") {
          void captionSample.current?.capture(name === "secondary-sub-start", value);
        }
        else if (name === "volume" && typeof value === "number") setVolume(value);
        else if (name === "current-ao") setAudioOutput(typeof value === "string" && value ? value : null);
        else if ((name === "vo-configured" || name === "video-out-params/w") && value) void reveal();
      }));
      if (!alive) return;
      stops.push(await listenEvents((event) => {
        if (!alive) return;
        if (event.event === "file-loaded") {
          if (!fileLoaded && local && data.at >= 1) resumeWatch = window.setTimeout(() => void retryResume(), 1_500);
          fileLoaded = true;
          mark("await-first-frame");
          setBuffering(false);
          setLoaded(true);
          void reveal();
          for (const subtitle of data.subtitles) {
            // An add-on subtitle that can't be read is noted in the log; playback goes on without it.
            void command("sub-add", [subtitle.url, "auto", subtitle.lang, subtitle.lang]).catch((error) => {
              let host = "";
              try { host = new URL(subtitle.url).host; } catch { /* Not a URL. */ }
              api.log("info", `Cinema mpv subtitle unavailable (${subtitle.lang}; ${host}): ${String(error).slice(0, 160)}`);
            });
          }
        } else if (event.event === "playback-restart") { restarted = true; advancedAt = performance.now(); void reveal(); }
        else if (event.event === "video-reconfig") void reveal();
        else if (event.event === "end-file" && event.reason === "error") {
          if (!startedRef.current) {
            api.log("info", "Cinema mpv could not open the source: web engine");
            giveUp("mpv-open-error");
          }
          else {
            setOptions(false);
            setVideoOut(false);
            setFailure(c("The stream could not be read"));
          }
        }
      }));
      if (!alive) return;
      if (data.at > 0) {
        mark("set-resume");
        await setProperty("start", String(Math.floor(data.at)));
      }
      if (!alive) return;
      mark("load-file");
      await command("loadfile", [source]);
      if (alive) {
        if (!fileLoaded && !startedRef.current) mark("await-file-loaded");
        setReady(true);
      }
    };
    const launch = start().catch((error) => {
      if (!alive) return;
      api.log("warn", `Cinema mpv could not start: ${String(error).replace(/https?:\/\/\S+/g, "address").slice(0, 300)}`);
      giveUp(local ? "mpv-local-open-error" : "mpv-online-open-error");
    });
    return () => {
      alive = false;
      audio.alive = false;
      window.clearTimeout(deadline);
      window.clearTimeout(localWatch);
      window.clearTimeout(resumeWatch);
      window.clearTimeout(audio.confirmation);
      if (!releaseSession) return;
      void launch.then(async () => {
        await audio.pending;
        await subtitleWrites.current;
        await Promise.allSettled(stops.map((stop) => Promise.resolve().then(stop)));
        if (initialized) await destroy().catch(() => {});
      }).catch(() => {}).finally(releaseSession);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data.url]);

  // Live settings: audio delay, subtitle size, place and delay, speakers, passthrough.
  useEffect(() => { if (ready) void setProperty("audio-delay", engine.audioDelay).catch(() => {}); }, [ready, engine.audioDelay]);
  useEffect(() => { if (ready) void setProperty("sub-scale", captions.size / 100).catch(() => {}); }, [ready, captions.size]);
  useEffect(() => {
    if (!ready) return;
    for (const [name, value] of Object.entries(subtitlePlacement(captions.position))) void setProperty(name, value).catch(() => {});
  }, [ready, captions.position]);
  useEffect(() => { if (ready) void setProperty("audio-channels", engine.channels === "auto" ? "auto-safe" : engine.channels).catch(() => {}); }, [ready, engine.channels]);
  // By value: the settings hand out a new list on every render, and each set made mpv re-open the audio decoder
  // (four times a second while the clock ran).
  const passthrough = engine.passthrough.join(",");
  const passthroughApplied = useRef(passthrough);
  useEffect(() => {
    if (!ready || passthroughApplied.current === passthrough) return;
    passthroughApplied.current = passthrough;
    void setProperty("audio-spdif", passthrough).catch(() => {});
  }, [ready, passthrough]);
  // Picture and sound settings changed while a film is open: the same options mpv got at start, set live,
  // so a change never waits for the next film.
  const liveVideo = useRef<string>("");
  useEffect(() => {
    if (!ready) return;
    const options = mpvOptions(engine, { size: captions.size, delay: captions.delay, languages: [], audioLanguages: [] });
    const live = ["video-sync", "interpolation", "tscale", "hwdec", "deinterlace", "target-colorspace-hint", "volume-max"] as const;
    const key = JSON.stringify([live.map((name) => options[name]), options.af ?? "", engine.quality]);
    if (key === liveVideo.current) return;
    const first = !liveVideo.current;
    const previous = liveVideo.current ? JSON.parse(liveVideo.current) as [string[], string, string] : null;
    liveVideo.current = key;
    if (first || !previous) return;
    void (async () => {
      for (const name of live) await setProperty(name, options[name]).catch((error) => api.log("warn", `Cinema mpv could not set ${name}: ${String(error).slice(0, 120)}`));
      await setProperty("af", options.af ?? "").catch(() => {});
      if (previous[2] !== engine.quality) {
        // mpv's own profile: applied, or its values put back ("restore", mpv 0.37+).
        await command("apply-profile", engine.quality === "high" ? ["high-quality"] : ["high-quality", "restore"]).catch((error) =>
          api.log("warn", `Cinema mpv could not switch the picture profile: ${String(error).slice(0, 120)}`));
      }
      window.setTimeout(() => void logMpvState("settings changed", engine), 3000);
    })();
  }, [ready, engine]); // eslint-disable-line react-hooks/exhaustive-deps
  // Exclusive output is read when mpv opens the audio device: a change during playback reopens it.
  const exclusiveApplied = useRef(engine.exclusive);
  useEffect(() => {
    if (!ready || exclusiveApplied.current === engine.exclusive) return;
    exclusiveApplied.current = engine.exclusive;
    void setProperty("audio-exclusive", engine.exclusive ? "yes" : "no").then(() => command("ao-reload")).catch((error) =>
      api.log("warn", `Cinema mpv could not reopen the audio output: ${String(error).slice(0, 160)}`));
  }, [ready, engine.exclusive]);
  // Bitstreaming can require WASAPI exclusive mode even if the user's exclusive switch is off.
  // Try shared PCM once, only while the picture is moving and the requested audio has no output.
  const hasAudio = tracks.some((track) => track.type === "audio");
  const selectedAudio = tracks.find((track) => track.type === "audio" && track.selected)?.id;
  const running = ready && loaded && started && !buffering && !paused && !ended;
  useEffect(() => {
    const audio = audioRecovery.current;
    if (!audio || !running || (!engine.exclusive && !passthrough) || audio.attempted || !hasAudio || hasAudioDevice(audioOutput)) return;
    let cancelled = false;
    const at = progress.current.time;
    const stillCurrent = () => audio.alive && exclusiveApplied.current === engine.exclusive && passthroughApplied.current === passthrough;
    const timer = window.setTimeout(async () => {
      if (!(progress.current.time > at + .25)) return;
      const [output, id] = await Promise.all([getText("current-ao"), getText("aid")]);
      if (cancelled || !stillCurrent() || audio.attempted || hasAudioDevice(output) || requestedAudio.current === "no") return;
      // A failed automatic selection can read as no. Pick an explicit track in that case.
      const previousId = typeof id === "string" && /^[1-9]\d*$/.test(id) ? id : selectedAudio ?? preferredMpvAudioId(tracks, captions.audio);
      if (previousId == null && !requestedAudio.current) return;
      audio.attempted = true;
      audio.pending = (async () => {
        await setProperty("audio-exclusive", "no");
        if (!stillCurrent()) return;
        await setProperty("audio-spdif", "");
        if (!stillCurrent()) return;
        const trackId = requestedAudio.current ?? (previousId == null ? null : String(previousId));
        if (!trackId || trackId === "no") return;
        await setProperty("aid", trackId);
        if (!stillCurrent()) return;
        audio.confirmation = window.setTimeout(async () => {
          if (!stillCurrent()) return;
          const [device, format, rate] = await Promise.all([getText("current-ao"), getText("audio-out-params/format"), getText("audio-out-params/samplerate")]);
          if (!stillCurrent() || !hasAudioDevice(device) || !pcmOutput(format, rate)) return;
          api.log("info", "Cinema mpv audio recovered in shared PCM");
          if (engine.exclusive) toast(c("Exclusive audio output unavailable: playing through the Windows mixer"), "warn");
        }, 1200);
      })().catch(() => { if (stillCurrent()) api.log("warn", "Cinema mpv shared PCM recovery could not be applied"); });
    }, 4000);
    return () => { cancelled = true; window.clearTimeout(timer); };
  }, [running, engine.exclusive, passthrough, hasAudio, selectedAudio, audioOutput, tracks, captions.audio]);
  // Once the picture runs, the active values go to the log: what to check when a setting seems to do nothing.
  useEffect(() => {
    if (!started) return;
    const timer = window.setTimeout(() => void logMpvState("playing", engine), 5000);
    return () => window.clearTimeout(timer);
  }, [started]); // eslint-disable-line react-hooks/exhaustive-deps

  const audioTracks = tracks.filter((track) => track.type === "audio");
  const subtitleTracks = tracks.filter((track) => track.type === "sub");
  const currentAudio = audioTracks.find((track) => track.selected);
  const currentSubtitle = subtitleTracks.find((track) => track.selected && track["main-selection"] !== 1);
  // A second, invisible dialogue track supplies timings from this copy of the film.
  // Never request another subtitle from the network or inspect the audio stream.
  const textTrack = (track: MpvTrack) => !track.forced && /^(subrip|srt|ass|ssa|webvtt|mov_text|text)$/i.test(track.codec ?? "");
  const embedded = subtitleTracks.filter((track) => track.external === false && textTrack(track) && !track.commentary);
  const preferred = audioOrCaptionLanguage(currentSubtitle?.lang);
  const spoken = audioOrCaptionLanguage(currentAudio?.lang);
  const reference = currentSubtitle?.external && textTrack(currentSubtitle) && currentAudio
    ? embedded.find((track) => preferred && audioOrCaptionLanguage(track.lang) === preferred)
      ?? embedded.find((track) => spoken && audioOrCaptionLanguage(track.lang) === spoken)
      ?? embedded.find((track) => track.default) ?? embedded[0]
    : undefined;
  const syncKey = reference ? [currentSubtitle?.id, reference.id, currentAudio?.id].join("/") : "";
  const syncReady = ready && loaded && started && !ended && !failure;
  const manual = manualDelay !== undefined;
  useEffect(() => {
    if (!syncReady || !syncKey || manual || !reference || automaticDelay?.key === syncKey) return;
    const timeout = window.setTimeout(() => sample.expire(), 8 * 60_000);
    const sample = dialogueSample(getText, (delay, speed = 1) => {
      window.clearTimeout(timeout);
      if (delay !== undefined) setAutomaticDelay({ key: syncKey, delay, speed });
      api.log("info", delay === undefined ? "Cinema captions: no consistent offset"
        : "Cinema captions: matched embedded dialogue, delay " + delay + " s, speed " + speed.toFixed(5));
      queueSubtitleWrite(() => setProperty("secondary-sid", "no"));
      captionSample.current = null;
    });
    const id = String(reference.id);
    captionSample.current = sample;
    queueSubtitleWrite(async () => {
      if (captionSample.current === sample) await setProperty("secondary-sid", id);
    });
    return () => {
      window.clearTimeout(timeout);
      sample.cancel();
      if (captionSample.current === sample) {
        captionSample.current = null;
        queueSubtitleWrite(() => setProperty("secondary-sid", "no"));
      }
    };
  }, [syncReady, syncKey, manual, reference?.id, automaticDelay?.key]);
  const subtitleDelay = manualDelay ?? (automaticDelay?.key === syncKey ? automaticDelay.delay : 0);
  // A hand-made delay keeps the speed found for this subtitle: only the shift is the user's.
  const subtitleSpeed = automaticDelay?.key === syncKey ? automaticDelay.speed : 1;
  useEffect(() => {
    if (ready) queueSubtitleWrite(() => setProperty("sub-delay", subtitleDelay));
  }, [ready, subtitleDelay]);
  useEffect(() => {
    if (ready) queueSubtitleWrite(() => setProperty("sub-speed", subtitleSpeed));
  }, [ready, subtitleSpeed]);

  const chooseSubtitle = (id: string) => {
    if (id === String(currentSubtitle?.id ?? "no")) return;
    queueSubtitleWrite(async () => {
      // Selecting the hidden reference for display requires releasing it first.
      await setProperty("secondary-sid", "no").catch(() => {});
      await setProperty("sid", id);
    });
  };

  // Subtitles on by themselves ("always", or "foreign" when no audio track speaks the preferred language),
  // decided once the file's tracks are known. The preferred language's own tracks first, not forced ones.
  const subtitlesDecided = useRef(false);
  useEffect(() => {
    if (subtitlesDecided.current || !loaded || !tracks.length) return;
    subtitlesDecided.current = true;
    if (!automaticCaptions(saved, audioTracks.map((track) => track.lang))) return;
    const wanted = audioOrCaptionLanguage(captions.language);
    const mine = subtitleTracks.filter((track) => wanted && audioOrCaptionLanguage(track.lang) === wanted);
    const pick = mine.find((track) => !track.forced) ?? mine[0];
    // Track selectors accept text IDs. The libmpv wrapper sends JavaScript numbers as doubles.
    if (pick) void setProperty("sid", String(pick.id)).catch(() => {});
  }, [loaded, tracks]); // eslint-disable-line react-hooks/exhaustive-deps

  // Downloads resume locally. Other playback uses the caller's history and account progress.
  // Progress: every few seconds and when leaving.
  useEffect(() => {
    const local = data.source === "file";
    const persist = local ? createResumeWriter(data.id) : onProgress;
    let active = true;
    const save = (leaving: boolean) => {
      const { time, duration: total, saved, presentedTime } = progress.current;
      if (!(total > 0) || (local ? !presentedTime : !(time > 0))) return;
      if (!leaving && Math.abs(time - saved) <= 3) return;
      progress.current.saved = time;
      persist(time, total);
    };
    const id = window.setInterval(() => { if (active) save(false); }, 4000);
    return () => {
      active = false;
      window.clearInterval(id);
      save(true);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // The WebView still receives the pointer while mpv draws the video underneath it.
  useEffect(() => {
    if (!active || !started || failure) return;
    const wake = (event?: PointerEvent) => {
      if (event?.type === "pointermove" && (event.pointerType !== "mouse" || !(event.movementX || event.movementY))) return;
      lastInput.current = Date.now();
      setHidden(false);
    };
    wake();
    window.addEventListener("pointermove", wake, { passive: true });
    window.addEventListener("pointerdown", wake, { passive: true });
    window.addEventListener("pointerup", wake, { passive: true });
    const timer = paused || options ? undefined
      : window.setInterval(() => setHidden(Date.now() - lastInput.current > idleMs), 500);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("pointermove", wake);
      window.removeEventListener("pointerdown", wake);
      window.removeEventListener("pointerup", wake);
    };
  }, [active, started, failure, paused, options]);

  // The bar moves at the press. Presses made in a row become one request: the player is not
  // asked for an exact seek, slow on a network stream, once per press.
  const seek = (seconds: number) => {
    const pending = pendingSeek.current;
    setElapsed((value) => Math.max(0, duration > 0 ? Math.min(duration, value + seconds) : value + seconds));
    pending.seconds += seconds;
    pending.hold = performance.now() + 600;
    if (pending.timer) return;
    pending.timer = window.setTimeout(() => {
      const total = pending.seconds;
      pending.seconds = 0;
      pending.timer = 0;
      if (total) void command("seek", [total, "relative+exact"]).catch(() => {});
    }, 160);
  };
  const toggle = () => {
    if (ended && nextEpisode) return nextEpisode();
    if (ended) { void command("seek", [0, "absolute"]).catch(() => {}); setEnded(false); }
    // Shown at the press; the player's own answer confirms it, and a refusal puts it back.
    const next = !paused;
    setPaused(next);
    void setProperty("pause", next).catch(() => setPaused(!next));
  };

  const saveCaptions = (update: Partial<typeof captions>) => void patchAster({ cinemaCaptions: { ...(useStore.getState().settings?.aster?.cinemaCaptions ?? {}), ...update } })
    .catch(() => toast(t("Could not save settings"), "warn"));
  const number = new Intl.NumberFormat(locale());
  const signed = new Intl.NumberFormat(locale(), { signDisplay: "exceptZero", minimumFractionDigits: 2, maximumFractionDigits: 2 });
  const percent = new Intl.NumberFormat(locale(), { style: "percent" });
  // Audio first, then subtitles; the look of the subtitles is set in Settings.
  const sections: CinemaOptionSection[] = useMemo(() => [
    { id: "audio", title: t("Audio"), options: [
      ...(audioTracks.length ? [{ kind: "choice" as const, id: "audio", icon: "headphones", label: c("Audio track"), title: t("Audio"), selected: String(currentAudio?.id ?? ""),
        choices: audioTracks.map((track, index) => ({ id: String(track.id), label: trackLabel(track, index) })),
        choose: (id: string) => { requestedAudio.current = id; void setProperty("aid", id).catch(() => {}); } }] : []),
      { kind: "adjust", id: "audio-delay", icon: "clock-play", label: c("Audio delay"), value: t("{n} s", { n: signed.format(engine.audioDelay) }),
        adjust: (step) => void saveCinemaEngine({ audioDelay: engine.audioDelay + step * audioDelayStep }) },
      { kind: "choice", id: "channels", icon: "device-speaker", label: c("Speakers"), selected: engine.channels,
        choices: (["auto", "stereo", "5.1", "7.1"] as const).map((id) => ({ id, label: id === "auto" ? c("Automatic") : id === "stereo" ? "Stereo" : id })),
        choose: (id) => void saveCinemaEngine({ channels: id as never }) },
      { kind: "choice", id: "passthrough", icon: "speakerphone", label: c("Passthrough to receiver"), selected: engine.passthrough.join(","),
        choices: [{ id: "", label: c("Off") }, { id: "ac3,eac3,dts", label: "Dolby Digital · DTS" }, { id: "ac3,eac3,dts,dts-hd,truehd", label: c("All (TrueHD, DTS-HD)") }],
        choose: (id) => void saveCinemaEngine({ passthrough: id ? id.split(",") as never : [] }) },
      { kind: "slider", id: "volume", icon: "volume", label: t("Volume"), value: volume, maximum: engine.boost ? 150 : 100,
        valueLabel: percent.format(volume / 100),
        adjust: (step) => void command("add", ["volume", step * 5]).catch(() => {}),
        set: (value) => void setProperty("volume", value).catch(() => {}) },
    ] },
    { id: "subtitles", title: t("Subtitles"), options: [
      { kind: "choice", id: "subtitles", icon: "subtitles", label: c("Subtitle track"), title: t("Subtitles"), selected: String(currentSubtitle?.id ?? "no"),
        choices: [{ id: "no", label: c("Subtitles off") }, ...subtitleChoiceOrder(subtitleTracks.map((track, index) =>
          ({ id: String(track.id), language: track.lang, label: trackLabel(track, index) })), captions.language)],
        choose: chooseSubtitle },
      { kind: "adjust", id: "sub-delay", icon: "clock", label: c("Subtitle delay"), value: t("{n} s", { n: signed.format(subtitleDelay) }),
        adjust: (step) => setManualDelay((value) => Math.round(((value ?? subtitleDelay) + step * .1) * 10) / 10) },
      { kind: "choice", id: "caption-position", icon: "arrows-vertical", label: c("Subtitle position"), selected: String(captions.position),
        choices: [...new Set([...captionPositions, captions.position])].sort((x, y) => x - y)
          .map((value) => ({ id: String(value), label: c("{n}% from the bottom", { n: number.format(value) }) })),
        choose: (id) => saveCaptions({ position: Number(id) }) },
      { kind: "choice", id: "caption-size", icon: "text-size", label: c("Subtitle size"), selected: String(captions.size),
        choices: captionSizes.map((value) => ({ id: String(value), label: percent.format(value / 100) })),
        choose: (id) => { const size = captionSizes.find((value) => String(value) === id); if (size) saveCaptions({ size }); } },
    ] },
  ], [tracks, captions.language, captions.position, captions.size, subtitleDelay, engine, volume]); // eslint-disable-line react-hooks/exhaustive-deps

  useRightStick(direction => {
    lastInput.current = Date.now();
    seek(direction === "left" ? -seekSeconds : seekSeconds);
  }, playerPriority, active && started && !hidden && !options && !failure && duration > 0, "seek");
  useInput((action) => {
    lastInput.current = Date.now();
    if (options) return "silent";
    // Andrea, 14 Dec: B closes the progress bar when it is on screen over a playing film; only with the bar
    // already gone does it close the video.
    if (action === "b" && started && !hidden && !paused && !ended) { lastInput.current = 0; setHidden(true); return; }
    if (hidden) { setHidden(false); if (action !== "b" && action !== "menu") return "silent"; }
    if (action === "b") return onClose();
    if (!started) return "silent";
    if (action === "a") return toggle();
    if (action === "menu") { setOptions(true); return; }
    if (action === "left" || action === "right") { seek((action === "left" ? -1 : 1) * seekSeconds); return "silent"; }
    if (action === "lb" || action === "rb") { seek((action === "lb" ? -1 : 1) * (shoulderSeekSeconds || seekSeconds)); return "silent"; }
    return "silent";
  }, playerPriority, active && !failure);
  useInput((action) => action === "b" ? onClose() : "silent", playerPriority, active && !!failure);

  // While it opens, no hints: B still goes back.
  const hints: Hint[] = failure ? [["b", "Back"]] : !started ? []
    : [["a", ended && nextEpisode ? c("Next episode") : paused ? "Resume" : "Pause"], ...seekHints(seekSeconds, shoulderSeekSeconds),
      ["menu", "Options"], ["b", "Back"]];
  useHints(hints, playerPriority, active && !options);

  // A finished download plays as a file: only Aster with the popcorn, never the stream screen (logo, phase, loader).
  const stream = !!data.torrentJobId && data.source !== "file";
  const playLabel = ended && nextEpisode ? t("Next episode") : t(paused ? "Resume" : "Pause");
  return <PlaybackShell title={data.name} busy={!started && !failure} hidden={!failure && hidden} transport={started && !failure} enter={false}
    dock={started && !failure ? <PlaybackTransport playing={!paused} ended={ended} nextEpisode={!!nextEpisode} elapsed={elapsed} duration={duration}
      label={playLabel} onToggle={toggle} onSeek={(time) => void command("seek", [time, "absolute"]).catch(() => {})} /> : undefined}>
    {failure ? <CinemaLoadingError title={data.name} artwork={data.artwork} message={failure} />
      : <OpeningUntilStarted started={started}>
        <CinemaLoadingScreen kind={data.source === "file" ? "file" : "stream"} title={data.name} artwork={data.artwork} jobId={data.torrentJobId} continued={stream}
          leaving={started} phase={data.source === "file" ? undefined : c(!loaded ? "Opening stream" : buffering ? "Buffering" : "Waiting for the first video frame")} />
      </OpeningUntilStarted>}
    {started && buffering && !failure && <span className="cinema-player-buffering" role="status">{c("Buffering")}</span>}
    {options && <CinemaOptions sections={sections} priority={optionsPriority} active={active} onClose={() => setOptions(false)} />}
  </PlaybackShell>;
}

/** Keeps the opening screen for its fade-out once the picture has started, then lets it go. */
function OpeningUntilStarted({ started, children }: { started: boolean; children: React.ReactNode }) {
  const [gone, setGone] = useState(false);
  useEffect(() => {
    if (!started) { setGone(false); return; }
    const timer = window.setTimeout(() => setGone(true), matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : 360);
    return () => window.clearTimeout(timer);
  }, [started]);
  return gone ? null : <>{children}</>;
}
