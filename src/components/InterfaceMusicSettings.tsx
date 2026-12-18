import { createPortal } from "react-dom";
import { AccountCard } from "./AccountCard";
import { useCallback, useRef, useState } from "react";
import { GameMusicSource, type GameMusicControl } from "./GameMusicSource";
import { GameThemePreview } from "./GameTheme";
import { rememberStream, resolveGameAudioSrc, verifyAudioSource, withThemeDownload, youtubeVideoId, type GameTrack } from "../gameMedia";
import { downloadYouTubeAudio, musicFile } from "../asterApi";
import { toSrc } from "../api";
import { errorText, t } from "../i18n";
import { soundtrackVolume, type InterfaceMusicSettings, type InterfaceTrack } from "../interfaceMusic";
import { persistInterfaceMusic } from "../aster";
import { usePageHidden } from "../hooks";
import ambientUrl from "../assets/aster-ambient.ogg";
import { toast, useStore } from "../store";
import { FolderPicker } from "./FolderPicker";

export function InterfaceMusicTrackPicker({ onSelect, onClose }: {
  onSelect: (track?: InterfaceTrack) => Promise<unknown>;
  onClose: () => void;
}) {
  const initial = useStore((state) => state.settings?.aster?.interfaceMusic?.track?.folder ?? state.settings?.aster?.musicFolder);
  const [localPicker, setLocalPicker] = useState(false);
  const settings = useStore((state) => state.settings?.aster?.interfaceMusic);
  const track = settings?.track;
  const volume = soundtrackVolume(settings?.volume);
  const start = Math.max(0, Math.min(60, Number(settings?.start) || 0));
  const title = track?.title || t("Quiet Light");
  const hidden = usePageHidden();
  const covered = useStore((state) => state.overlay !== null || state.launching !== null);
  const [preview, setPreview] = useState(false);
  const stopPreview = useCallback(() => setPreview(false), []);
  const previewFailed = useCallback(() => {
    setPreview(false);
    toast(t("Could not play this track"), "warn");
  }, []);
  const previewTrack: GameTrack = {
    src: track?.path ?? ambientUrl, title, start,
    kind: track ? youtubeVideoId(track.path) ? "youtube" : "local" : undefined,
    normalize: false, surround: false,
  };
  const change = (patch: Partial<InterfaceMusicSettings>) => {
    void persistInterfaceMusic(patch).catch((error) => toast(errorText(error), "warn"));
  };
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [removeError, setRemoveError] = useState("");
  const pending = useRef(false);
  const [saving, setSaving] = useState(false);

  async function choose(path: string | null) {
    if (pending.current) return;
    if (path === null) return setLocalPicker(false);
    pending.current = true;
    setSaving(true);
    try {
      const track = await musicFile(path);
      await verifyAudioSource(toSrc(track.path), true);
      const folder = track.path.replace(/[^\\/]+$/, "");
      await onSelect({ path: track.path, folder, title: track.title });
      onClose();
    } catch (error) {
      pending.current = false;
      setSaving(false);
      toast(errorText(error), "warn");
    }
  }

  async function restore() {
    if (pending.current) return;
    pending.current = true;
    setSaving(true);
    setRemoveError("");
    try {
      await onSelect(undefined);
      setConfirmRemove(false);
    } catch (error) {
      setRemoveError(errorText(error));
    } finally {
      pending.current = false;
      setSaving(false);
    }
  }
  const controls: GameMusicControl[] = [
    { id: "preview", icon: preview ? "pause" : "play", label: t(preview ? "Stop preview" : "Preview"),
      pressed: preview, disabled: volume === 0 && !preview, run: () => setPreview((current) => !current) },
    { id: "volume", icon: "audio", label: t("Track volume"), value: volume + "%",
      slider: { value: volume, step: 1, set: (volume) => change({ volume }) } },
    { id: "start", icon: "clock", label: t("Starts at"), value: t("{n} s", { n: start }),
      slider: { value: start, max: 60, step: 1, set: (start) => change({ start }) } },
    { id: "enabled", icon: "music", label: t("Background music"), checked: settings?.enabled !== false,
      run: () => change({ enabled: settings?.enabled === false }) },
    { id: "surround", icon: "audio", label: t("7.1 surround for background music"), checked: settings?.surround !== false,
      run: () => change({ surround: settings?.surround === false }) },
    ...(track ? [{ id: "remove", icon: "trash", iconOnly: true, label: t("Remove audio"), run: () => {
      stopPreview(); setRemoveError(""); setConfirmRemove(true);
    } }] : []),
  ];
  if (!localPicker) return <>
    {preview && <GameThemePreview track={previewTrack} gain={volume / 100} bundledSource={track ? undefined : ambientUrl}
      active={!hidden && !covered && !confirmRemove && volume > 0} onStop={stopPreview} onFailure={previewFailed} />}
    <GameMusicSource title={t("Background music")} active={!confirmRemove} visible trackTitle={title}
      controls={controls} onOpenResult={stopPreview}
      onLocal={() => { stopPreview(); setLocalPicker(true); }} onClose={onClose}
      onYouTube={async (result, mode, requestId?: string, signal?: AbortSignal) => {
      if (mode === "download") {
        await withThemeDownload(async () => {
          const downloaded = await downloadYouTubeAudio(result.id, "aster-interface-soundtrack", requestId, signal);
          await verifyAudioSource(await resolveGameAudioSrc(downloaded.path, undefined, true), true, signal);
          await onSelect(downloaded);
        });
      } else {
        const media = await rememberStream(result.id);
        await verifyAudioSource(media.url, false, signal);
        await onSelect({ path: "https://www.youtube.com/watch?v=" + result.id, title: media.title || result.title });
      }
      onClose();
    }} />
    {confirmRemove && createPortal(<AccountCard role="alertdialog" title={t("Delete this track?")} intro={track?.title}
      busy={saving} feedback={removeError} onClose={() => { if (!pending.current) setConfirmRemove(false); }} actions={[
        { id: "no", icon: "back", label: t("No"), run: () => setConfirmRemove(false) },
        { id: "yes", icon: "trash", label: t("Yes"), run: () => void restore() },
      ]} />, document.querySelector(".app") ?? document.body)}
  </>;

  return <FolderPicker active={!saving} initial={initial} mode="audio" title={t("Choose a track")} cancelDirect
    onDone={(path) => { void choose(path); }} />;
}
