import { AnimatePresence, useIsPresent } from "motion/react";
import { useCallback, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { toSrc } from "../api";
import { setArtworkProviderKey } from "../asterApi";
import { downloadCurtainSoundbite, importCurtainSoundbite, searchCurtainSoundbites, type IidbSoundbite } from "../curtainMediaApi";
import { gameAudioGain, type GameTrack } from "../gameMedia";
import { usePageHidden } from "../hooks";
import { failureCode } from "../failureCodes";
import { errorText, t } from "../i18n";
import { toast, useStore } from "../store";
import type { Game } from "../types";
import { AccountCard } from "./AccountCard";
import { FolderPicker } from "./FolderPicker";
import { GameMusicSource, type GameMusicControl } from "./GameMusicSource";
import { GameThemePreview } from "./GameTheme";
import { IidbKeyPrompt } from "./IidbKeyPrompt";

type Props = {
  game: Game;
  current?: GameTrack;
  onApply: (track: GameTrack | undefined) => Promise<void>;
  onClose: () => void;
};

function previousQuery(key: string, name: string) {
  try { return localStorage.getItem(key) ?? name; }
  catch { return name; }
}

export function CurtainSoundPicker({ game, current, onApply, onClose }: Props) {
  const queryKey = "aster-curtain-sound:" + game.id;
  const [initialQuery] = useState(() => previousQuery(queryKey, game.name));
  const [dialog, setDialog] = useState<"local" | "credential" | "remove" | null>(null);
  const [busy, setBusy] = useState(false);
  const [removeError, setRemoveError] = useState("");
  const [preview, setPreview] = useState<{ track: GameTrack; id?: string }>();
  const saving = useRef(false);
  const clips = useRef(new Map<string, IidbSoundbite>());
  const present = useIsPresent();
  const hidden = usePageHidden();
  const covered = useStore((state) => state.overlay !== null || state.launching !== null);
  const master = useStore((state) => state.settings?.aster?.launchSoundbiteVolume);
  const musicFolder = useStore((state) => state.settings?.aster?.musicFolder);
  const active = present && !dialog;
  const volume = current?.volume ?? 100;
  const stop = useCallback(() => setPreview(undefined), []);
  const failPreview = useCallback(() => {
    stop();
    toast(t("Could not preview the soundbite"), "warn");
  }, [stop]);
  const [credentialVersion, setCredentialVersion] = useState(0);
  const search = useCallback(async (term: string, signal: AbortSignal) => {
    try { localStorage.setItem(queryKey, term); } catch { /* The search still works without local storage. */ }
    try {
      const results = await searchCurtainSoundbites(term);
      if (!signal.aborted) clips.current = new Map(results.map((clip) => [clip.id, clip]));
      return results.map((clip) => ({
        id: clip.id, title: clip.title === "iiDB Soundbite" ? t("iiDB Soundbite") : clip.title, uploader: clip.gameTitle,
        duration: clip.durationMs == null ? null : clip.durationMs / 1000,
      }));
    } catch (error) {
      const code = failureCode(error);
      if (!signal.aborted && (code === "iidb.key_required" || code === "iidb.key_invalid")) {
        setDialog((current) => current ?? "credential");
      }
      throw error;
    }
  }, [queryKey]);

  function previewClip(id: string) {
    const clip = clips.current.get(id);
    if (!clip) return;
    setPreview((playing) => playing?.id === id ? undefined : {
      id, track: { src: clip.previewUrl, title: clip.title, loop: false },
    });
  }

  async function assign(load: () => Promise<{ path: string; title: string }>) {
    const clip = await load();
    const latest = useStore.getState().settings?.aster?.gameMedia?.[game.id]?.curtain?.track;
    await onApply({ src: clip.path, title: clip.title, volume: latest?.volume ?? 100, loop: false });
    toast(t("Soundbite applied"), "good");
  }

  async function download(id: string, requestId: string) {
    const clip = clips.current.get(id);
    if (clip) await assign(() => downloadCurtainSoundbite(game.id, clip, requestId));
  }

  async function importFile(path: string | null) {
    setDialog(null);
    if (!path) return;
    setBusy(true);
    try { await assign(() => importCurtainSoundbite(game.id, path)); }
    catch (error) { toast(errorText(error), "warn"); }
    finally { setBusy(false); }
  }

  async function remove() {
    if (saving.current) return;
    saving.current = true;
    setBusy(true);
    setRemoveError("");
    try {
      await onApply(undefined);
      toast(t("Soundbite removed"), "good");
      setDialog(null);
    } catch (error) { setRemoveError(errorText(error)); }
    finally {
      setBusy(false);
      saving.current = false;
    }
  }

  async function saveCredential(value: string | null) {
    setDialog(null);
    if (value === null) return;
    setBusy(true);
    try {
      await setArtworkProviderKey("iidb", "key", value);
      if (value) setCredentialVersion((version) => version + 1);
      else toast(t("Credential removed"));
    } catch (error) { toast(errorText(error), "warn"); }
    finally { setBusy(false); }
  }

  const currentPreview = !!preview && !preview.id;
  const controls: GameMusicControl[] = current ? [
    { id: "preview", icon: currentPreview ? "pause" : "play", label: t(currentPreview ? "Stop preview" : "Preview"),
      pressed: currentPreview, run: () => setPreview(currentPreview ? undefined : { track: current }) },
    { id: "volume", icon: "audio", label: t("Soundbite volume"), value: volume + "%",
      detail: t("Adjust the soundbite volume for this game."),
      slider: { value: volume, set: (next) => {
        const latest = useStore.getState().settings?.aster?.gameMedia?.[game.id]?.curtain?.track;
        if (latest) void onApply({ ...latest, volume: next }).catch((error) => toast(errorText(error), "warn"));
      } } },
    { id: "remove", icon: "trash", label: t("Remove soundbite"), iconOnly: true,
      run: () => { stop(); setRemoveError(""); setDialog("remove"); } },
  ] : [];

  return <>
    {preview && <GameThemePreview track={preview.track} active={active && !hidden && !covered && !busy}
      gain={gameAudioGain(volume, master)} bundledSource={toSrc(preview.track.src)} onStop={stop} onFailure={failPreview} />}
    <GameMusicSource game={game} title={t("Soundbites")} active={active} visible busy={busy}
      trackTitle={current && (current.title || current.src.split(/[\\/]/).pop())} controls={controls}
      onLocal={() => { stop(); setDialog("local"); }} onClose={onClose}
      soundbite={{ initialQuery, search, download, previewId: preview?.id, preview: previewClip, stop, credentialVersion }} />
    <AnimatePresence>
      {present && dialog === "credential" && <IidbKeyPrompt key="credential" onDone={(value) => { void saveCredential(value); }} />}
      {present && dialog === "local" && <FolderPicker key="local" mode="audio" initial={current?.folder || musicFolder}
        title={t("Choose an audio file")} onDone={(path) => { void importFile(path); }} />}
    </AnimatePresence>
    {present && createPortal(<AnimatePresence>{dialog === "remove" && <AccountCard key="remove" role="alertdialog"
      title={t("Remove this soundbite?")} intro={current?.title} busy={busy} feedback={removeError}
      onClose={() => { if (!saving.current) setDialog(null); }} actions={[
        { id: "no", icon: "back", label: t("No"), run: () => setDialog(null) },
        { id: "yes", icon: "trash", label: t("Yes"), pending: busy, run: () => void remove() },
      ]} />}</AnimatePresence>, document.querySelector(".app") ?? document.body)}
  </>;
}
