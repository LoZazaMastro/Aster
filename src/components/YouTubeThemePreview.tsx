import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { forgetStream, gameAudioGain, rememberStream, youtubeVideoId, type GameTrack } from "../gameMedia";
import { claimGameThemePreview } from "../gameThemePreviewAudio";
import { usePageHidden } from "../hooks";
import { errorText, t } from "../i18n";
import { toast, useStore } from "../store";
import { PanelList } from "./PanelList";
import "./youtube-theme-preview.css";

type PreviewPhase = "idle" | "loading" | "playing" | "paused" | "error";

export function useYouTubeAudioPreview(enabled: boolean, masterVolume?: number) {
  const [phase, setPhase] = useState<PreviewPhase>("idle");
  const [id, setId] = useState<string>();
  const selected = useRef<string | undefined>(undefined);
  const [error, setError] = useState("");
  const audio = useRef<HTMLAudioElement | null>(null);
  const focus = useRef<ReturnType<typeof claimGameThemePreview> | null>(null);
  const volume = gameAudioGain(50, masterVolume);

  const dispose = useCallback(() => {
    const clip = audio.current;
    audio.current = null;
    selected.current = undefined;
    if (clip) {
      clip.onended = null;
      clip.onerror = null;
      clip.pause();
      clip.removeAttribute("src");
      clip.load();
    }
    focus.current?.release();
    focus.current = null;
  }, []);
  const stop = useCallback(() => {
    dispose();
    setPhase("idle");
    setId(undefined);
  }, [dispose]);

  useEffect(() => {
    stop();
    return dispose;
  }, [dispose, enabled, stop]);
  useEffect(() => {
    if (!audio.current) return;
    if (volume > 0) audio.current.volume = volume;
    else stop();
  }, [stop, volume]);

  function toggle(nextId: string) {
    if (!enabled || !nextId || volume <= 0) return;
    if (selected.current !== nextId) dispose();
    if (audio.current && focus.current) {
      audio.current.pause();
      focus.current.release();
      focus.current = null;
      setPhase("paused");
      return;
    }
    const clip = audio.current ?? new Audio();
    clip.volume = volume;
    clip.preload = "none";
    audio.current = clip;
    selected.current = nextId;
    setId(nextId);
    const lease = claimGameThemePreview(stop);
    focus.current = lease;
    const fail = (reason?: unknown) => {
      if (audio.current !== clip || !lease.isCurrent()) return;
      dispose();
      setError(typeof reason === "string" || reason instanceof Error ? errorText(reason instanceof Error ? reason.message : reason) : t("Could not play this track"));
      setPhase("error");
    };
    clip.onerror = () => {
      if (audio.current !== clip || !lease.isCurrent()) return;
      forgetStream(nextId);
      fail();
    };
    clip.onended = stop;
    setPhase("loading");
    void Promise.all([clip.getAttribute("src") || rememberStream(nextId).then((media) => media.url), lease.ready]).then(async ([url, ready]) => {
      if (audio.current !== clip || !lease.isCurrent()) return;
      if (!ready) { fail(); return; }
      if (!clip.getAttribute("src")) clip.src = url;
      await clip.play();
      if (audio.current === clip && lease.isCurrent()) setPhase("playing");
    }).catch(fail);
  }

  return { id, phase, error, toggle, stop };
}

export function YouTubeThemePreview({ track, reason, onClose }: { track: GameTrack; reason?: string; onClose: () => void }) {
  const hidden = usePageHidden();
  const covered = useStore((state) => state.overlay !== null || state.launching !== null || state.setupStep !== null);
  useEffect(() => {
    if (hidden || covered) close.current();
  }, [covered, hidden]);
  const id = youtubeVideoId(track.src);
  const close = useRef(onClose);
  close.current = onClose;
  const [ready, setReady] = useState<string>();
  useEffect(() => {
    if (!id || hidden || covered) return;
    const lease = claimGameThemePreview(() => close.current());
    void lease.ready.then((ok) => {
      if (!lease.isCurrent()) return;
      if (ok) setReady(id);
      // If another player cannot pause, the official link remains available.
    });
    return () => { lease.release(); };
  }, [id, hidden, covered]);
  if (hidden || covered) return null;
  const params = new URLSearchParams({ autoplay: "1", playsinline: "1" });
  if (id && (track.loop ?? true)) {
    params.set("loop", "1");
    params.set("playlist", id);
  }
  if (track.start && track.start > 0) params.set("start", String(Math.floor(track.start)));

  return <PanelList title={track.title || t("YouTube video")} onClose={onClose} rows={id ? [{
    id: "open", label: t("Open preview on YouTube"), run: () => {
      void api.openUrl(`https://www.youtube.com/watch?v=${id}`).catch((error) => toast(errorText(error), "warn"));
    },
  }] : []}>
    <p className="aster-panel-copy" role="status">{reason && reason + " "}{t("If this video cannot play here, open the preview on YouTube.")}</p>
    {ready === id && id && <iframe className="youtube-theme-preview" title={t("YouTube video")}
      src={`https://www.youtube-nocookie.com/embed/${id}?${params}`}
      allow="autoplay; encrypted-media; fullscreen; picture-in-picture" referrerPolicy="strict-origin-when-cross-origin" allowFullScreen />}
    {!id && <p className="aster-panel-copy">{t("Enter a valid YouTube video link")}</p>}
  </PanelList>;
}
