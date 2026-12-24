import { useCallback, useEffect, useRef, useState } from "react";
import { api, isTauri } from "../api";
import { resolveGameAudioSrc, youtubeVideoId } from "../gameMedia";
import { useCinemaMusicHold, useGameThemePreviewActive, useMusicResumeFade } from "../gameThemePreviewAudio";
import { AUDIO_ENDPOINT_CHANGE, interfaceSoundtrack, soundtrackVolume } from "../interfaceMusic";
import { interfaceMixerState, resumeInterfaceMixer, useInterfaceMusicMixer } from "../interfaceMusicMix";
import { HEADPHONE_DUCK_MS, useHeadphoneLeakPlaying } from "../headphoneLeak";
import { useMusic } from "../music";
import { useGameThemeHoldsMusic } from "./GameTheme";
import { useHomeIntro } from "../homeIntro";
import { useModeTransition } from "../shellPower";
import { gamesRunning, useStore } from "../store";
import { externalMediaReason, useExternalMediaBlocks } from "../userMusicPlayback";
import ambientUrl from "../assets/aster-ambient.ogg";

const mediaEvents = ["play", "playing", "pause", "ended", "volumechange", "emptied", "error"] as const;

export function InterfaceMusic({ blocked, idle, callHold = false }: { blocked: boolean; idle: boolean; callHold?: boolean }) {
  // After setup's last A nothing plays until the Home has composed itself; then the soundtrack fades in slowly.
  const intro = useHomeIntro((state) => state.playing);
  const fadeIn = useHomeIntro((state) => state.musicFade);
  const online = useStore((state) => !!youtubeVideoId(state.settings?.aster?.interfaceMusic?.track?.path ?? ""));
  // Web Audio cannot read a cross-origin media stream. Give online playback its own audio element.
  return <SoundtrackPlayer key={online ? "online" : "local"} online={online} blocked={blocked || intro} idle={idle} fadeIn={fadeIn} callHold={callHold} />;
}

function SoundtrackPlayer({ blocked, idle, online, fadeIn, callHold }: { blocked: boolean; idle: boolean; online: boolean; fadeIn: number; callHold: boolean }) {
  // Read when the music starts, not a reason to start it again: the first start after the Home composes itself fades in slowly.
  const introFade = useRef(fadeIn);
  introFade.current = fadeIn;
  const settings = useStore((state) => state.settings?.aster);
  const loaded = useStore((state) => state.loaded);
  const nativePlayer = useStore((state) => !!state.watching || state.appInFront || gamesRunning(state).length > 0);
  const musicPlaying = useMusic((state) => state.playing || state.fullscreen);
  const previewActive = useGameThemePreviewActive();
  // A game theme about to start, or handing over to the next game's: the soundtrack waits instead of slipping in between.
  const themeHold = useGameThemeHoldsMusic();
  const cinemaHold = useCinemaMusicHold();
  const resumeFade = useMusicResumeFade();
  // Aster's headphones on the Music step of setup: the background steps aside, slowly, and comes back the same way.
  const headphones = useHeadphoneLeakPlaying();
  const headphonesFade = useRef(false);
  const audio = useRef<HTMLAudioElement | null>(null);
  const beforeCall = useRef<boolean | undefined>(undefined);
  const attach = useCallback((node: HTMLAudioElement | null) => {
    if (audio.current && audio.current !== node) audio.current.pause();
    if (node) node.volume = 0;
    audio.current = node;
  }, []);
  const [otherMedia, setOtherMedia] = useState(false);
  const otherMediaName = useRef("");
  const [resolved, setResolved] = useState<{ path: string; url: string | null }>();
  const [desktopSource, setDesktopSource] = useState<string | null>(null);
  const soundtrack = interfaceSoundtrack(settings);
  const track = soundtrack?.track;
  const currentTrack = track?.path;
  const volume = soundtrackVolume(soundtrack?.volume);
  const enabled = loaded && soundtrack !== null && volume > 0;
  const startAt = Math.max(0, Number(soundtrack?.start) || 0);
  const source = currentTrack ? resolved?.path === currentTrack ? resolved.url ?? ambientUrl : undefined : ambientUrl;
  const viewBlocked = blocked || (idle && !(source && desktopSource === source));
  // Spotify, YouTube Music or another app's media session, from the reading game themes share.
  const externalMedia = useExternalMediaBlocks(enabled && !viewBlocked && isTauri);
  const play = enabled && !viewBlocked && !nativePlayer && !musicPlaying && !otherMedia && !externalMedia && !previewActive && !headphones && !callHold && !themeHold;
  // Every hold and release goes to the log with what caused it, so an interruption names itself.
  const holds = !enabled ? "" : [blocked && "screen", !blocked && viewBlocked && "window-hidden", nativePlayer && "game-app-or-trailer",
    musicPlaying && "user-music", otherMedia && `media:${otherMediaName.current}`, externalMedia && `external:${externalMediaReason()}`,
    previewActive && "theme-preview", themeHold && "game-theme", headphones && "headphones", callHold && "discord-call"].filter(Boolean).join(",");
  useEffect(() => {
    if (!enabled) return;
    const player = audio.current;
    api.log("info", `interface music: ${play ? "play" : `hold (${holds})`} at=${player ? Math.round(player.currentTime) : "-"}s ` +
      `hidden=${document.hidden} focus=${document.hasFocus()} ${interfaceMixerState()}`);
  }, [enabled, play, holds]);
  useInterfaceMusicMixer(audio, loaded && !online ? source : undefined, source === ambientUrl, soundtrack?.surround !== false);

  // An explicit switch can carry the already-playing track. A player that was quiet stays quiet.
  useEffect(() => useModeTransition.subscribe((current, previous) => {
    if (current.desktopHandoff === previous.desktopHandoff) return;
    const player = audio.current;
    setDesktopSource(current.desktopHandoff && player && !player.paused && !player.ended ? player.getAttribute("src") : null);
  }), []);

  useEffect(() => {
    if (!currentTrack || !enabled) return;
    let live = true;
    const storeUrl = (url: string | null) => { if (live) setResolved({ path: currentTrack, url }); };
    void resolveGameAudioSrc(currentTrack, undefined, !online).then(storeUrl, () => storeUrl(null));
    return () => { live = false; };
  }, [currentTrack, enabled, online]);

  useEffect(() => {
    if (!enabled) return;
    const update = (event?: Event) => {
      if (event?.target === audio.current) return;
      const active = Array.from(document.querySelectorAll<HTMLMediaElement>("audio,video")).find(
        (item) => item !== audio.current && !item.paused && !item.ended && !item.muted && item.volume > 0,
      );
      // Which element it is, by its markers and never its address: tag, data attributes, class, readiness.
      if (active) otherMediaName.current = [active.tagName.toLowerCase(), ...Object.keys(active.dataset), active.className && `.${active.className}`,
        `ready=${active.readyState}`].filter(Boolean).join(" ");
      setOtherMedia(!!active);
    };
    mediaEvents.forEach((event) => document.addEventListener(event, update, true));
    const observer = new MutationObserver((records) => {
      if (records.some(({ removedNodes }) => Array.from(removedNodes).some(
        (node) => node instanceof HTMLMediaElement || node instanceof Element && !!node.querySelector("audio,video"),
      ))) update();
    });
    observer.observe(document.body, { childList: true, subtree: true });
    update();
    return () => {
      observer.disconnect();
      mediaEvents.forEach((event) => document.removeEventListener(event, update, true));
    };
  }, [enabled]);

  useEffect(() => {
    const player = audio.current;
    if (!player) return;
    // The ring must take the floor before a fade or a hidden page's next frame.
    // Leave the source, playhead and every other media session alone.
    if (callHold) {
      beforeCall.current ??= !player.paused && !player.ended;
      player.volume = 0;
      if (!player.paused) player.pause();
      return;
    }
    const alreadyQuiet = beforeCall.current === false;
    beforeCall.current = undefined;
    if (alreadyQuiet && play) return;
    if (!source) { player.pause(); return; }
    let active = true;
    let frame = 0;
    let recoverTimer = 0;
    let starting = false;
    if (headphones) headphonesFade.current = true;
    const fadeTime = headphonesFade.current ? HEADPHONE_DUCK_MS : play ? Math.max(1, resumeFade, introFade.current) : 240;
    if (play) headphonesFade.current = false;
    const to = play ? volume / 100 : 0;
    const pauseAtSilence = () => {
      document.removeEventListener("visibilitychange", finishIfHidden);
      player.volume = 0;
      player.pause();
    };
    // A window hidden during the fade may receive no further animation frames.
    const finishIfHidden = () => {
      if (!document.hidden) return;
      cancelAnimationFrame(frame);
      frame = 0;
      pauseAtSilence();
    };
    const fade = (start: number) => {
      cancelAnimationFrame(frame);
      const from = player.volume;
      const render = (now: number) => {
        if (!active) return;
        const step = Math.max(0, Math.min(1, (now - start) / fadeTime));
        player.volume = Math.max(0, Math.min(1, from + (to - from) * step));
        if (step < 1) frame = requestAnimationFrame(render);
        else {
          frame = 0;
          if (!play) pauseAtSilence();
        }
      };
      frame = requestAnimationFrame(render);
    };
    let refused = "";
    const retry = () => {
      if (!active || starting || player.ended) return;
      starting = true;
      resumeInterfaceMixer();
      // A start that never answers must not block the next attempt.
      const pending = window.setTimeout(() => {
        if (!active || !starting) return;
        starting = false;
        if (refused !== "pending") api.log("warn", `interface music: start did not answer at=${Math.round(player.currentTime)}s ${interfaceMixerState()}`);
        refused = "pending";
      }, 3000);
      void player.play().then(() => { refused = ""; if (active) fade(performance.now()); }, (error) => {
        const name = error?.name ?? "error";
        if (active && refused !== name) api.log("warn", `interface music: start refused (${name}) ${interfaceMixerState()}`);
        refused = name;
        if (!active || name !== "NotAllowedError") return;
        window.addEventListener("pointerdown", retry, { once: true });
        window.addEventListener("keydown", retry, { once: true });
      }).finally(() => { window.clearTimeout(pending); starting = false; });
    };
    // Andrea, 11 Dec (E80): after the second game the soundtrack said «play» with its mixer still suspended,
    // and stayed silent: the recovery waited for a key, a click or the focus, and the pad gives none of them.
    // While the music is wanted, keep starting it and waking its mixer.
    const keepAlive = play ? window.setInterval(() => {
      if (!active || document.hidden) return;
      resumeInterfaceMixer();
      if (player.paused) retry();
    }, 2000) : 0;
    // What the player itself reports while the soundtrack is wanted: a pause nobody here asked
    // for, a stall, an end without looping. At most one line every few seconds per kind.
    const reported = new Map<string, number>();
    const report = (event: Event) => {
      const now = performance.now();
      // A looping track waits for an instant every time it wraps to its start: that is not an interruption.
      if (event.type === "waiting" && player.loop && player.currentTime < .5) return;
      if (!active || now - (reported.get(event.type) ?? -Infinity) < 5000) return;
      reported.set(event.type, now);
      api.log(event.type === "waiting" ? "info" : "warn", `interface music: player ${event.type} while wanted at=${Math.round(player.currentTime)}s ` +
        `ready=${player.readyState} network=${player.networkState} error=${player.error?.code ?? "none"} loop=${player.loop} ` +
        `hidden=${document.hidden} focus=${document.hasFocus()} ${interfaceMixerState()}`);
    };
    const reportedEvents = ["pause", "ended", "stalled", "waiting", "error", "emptied"] as const;
    const recover = () => {
      if (!active || player.ended || player.error) return;
      window.clearTimeout(recoverTimer);
      recoverTimer = window.setTimeout(() => {
        if (!active || player.ended || player.error) return;
        if (player.paused) retry();
        else if (frame === 0 && Math.abs(player.volume - to) > .005) fade(performance.now());
      }, 180);
    };
    if (play) {
      retry();
      reportedEvents.forEach((event) => player.addEventListener(event, report));
      player.addEventListener("pause", recover);
      player.addEventListener("canplay", recover);
      window.addEventListener("focus", recover);
      window.addEventListener(AUDIO_ENDPOINT_CHANGE, recover);
      document.addEventListener("visibilitychange", recover);
    } else if ((previewActive && !cinemaHold) || player.paused || document.hidden) {
      pauseAtSilence();
    } else {
      document.addEventListener("visibilitychange", finishIfHidden);
      fade(performance.now());
    }
    return () => {
      active = false;
      window.clearInterval(keepAlive);
      window.clearTimeout(recoverTimer);
      cancelAnimationFrame(frame);
      reportedEvents.forEach((event) => player.removeEventListener(event, report));
      player.removeEventListener("pause", recover);
      player.removeEventListener("canplay", recover);
      window.removeEventListener("focus", recover);
      window.removeEventListener(AUDIO_ENDPOINT_CHANGE, recover);
      document.removeEventListener("visibilitychange", recover);
      document.removeEventListener("visibilitychange", finishIfHidden);
      window.removeEventListener("pointerdown", retry);
      window.removeEventListener("keydown", retry);
    };
  }, [play, previewActive, cinemaHold, resumeFade, source, volume, headphones, callHold]);

  useEffect(() => {
    const player = audio.current;
    if (player && player.readyState > 0 && startAt < player.duration) player.currentTime = startAt;
  }, [startAt, source]);

  return loaded && <audio ref={attach} data-interface-music preload="none" crossOrigin={online ? undefined : "anonymous"} src={source} aria-hidden="true"
    loop={startAt === 0}
    onPause={() => setDesktopSource(null)}
    onError={() => {
      setDesktopSource(null);
      if (currentTrack && source && source !== ambientUrl) setResolved({ path: currentTrack, url: null });
    }}
    onLoadedMetadata={({ currentTarget }) => {
      if (startAt > 0 && startAt < currentTarget.duration) currentTarget.currentTime = startAt;
    }}
    onEnded={({ currentTarget }) => {
      if (play && startAt > 0) {
        currentTarget.currentTime = startAt < currentTarget.duration ? startAt : 0;
        void currentTarget.play().catch(() => {});
      } else setDesktopSource(null);
    }} />;
}
