import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence } from "motion/react";
import { isTauri, toSrc } from "../api";
import { downloadYouTubeAudio, musicFile, saveCurtainBackground, type YouTubeResult } from "../asterApi";
import { gameThemeEffects, persistGameMedia, rememberStream, resolveGameAudioSrc, saveGameMedia, verifyAudioSource, withThemeDownload, type CurtainSettings, type GameTrack } from "../gameMedia";
import { usePageHidden } from "../hooks";
import { errorText, t } from "../i18n";
import { toast, useStore } from "../store";
import type { Game } from "../types";
import { ArtPicker } from "./ArtPicker";
import { CurtainEditor } from "./CurtainEditor";
import { CurtainSoundPicker } from "./CurtainSoundPicker";
import { FolderPicker } from "./FolderPicker";
import { FirstVisitGuide, useFirstVisit, type GuideStep } from "./FirstVisitGuide";
import { GameThemePreview } from "./GameTheme";
import { YouTubeThemePreview } from "./YouTubeThemePreview";
import { GameMusicSource, type GameMusicControl } from "./GameMusicSource";
import { AccountCard } from "./AccountCard";

type Dialog = "local" | "theme-delete" | "youtube-preview" | null;
type MediaProps = { game: Game; onClose: () => void };
const GUIDE_STEPS: GuideStep[] = [
  { target: "row-search", title: "Search on YouTube", text: "Choose a track on this PC or find a soundtrack on YouTube." },
  { target: "row-track", title: "Game theme", text: "Your soundtrack follows the game from the Games carousel to its details." },
];

export function GameMediaSettings({ game, category, onClose }: MediaProps & { category: "curtain" | "theme" }) {
  return category === "curtain" ? <GameCurtainSettings game={game} onClose={onClose} /> : <GameThemeSettings game={game} onClose={onClose} />;
}

function GameCurtainSettings({ game, onClose }: MediaProps) {
  const curtain = useStore((s) => s.settings?.aster?.gameMedia?.[game.id]?.curtain);
  const liveGame = useStore((s) => s.games.find((entry) => entry.id === game.id)) ?? game;
  const [picker, setPicker] = useState<"sound" | "background">();
  const update = (patch: Partial<CurtainSettings>) => {
    const before = useStore.getState().settings?.aster?.gameMedia?.[game.id]?.curtain;
    return persistGameMedia(game.id, { curtain: { ...before, ...patch } });
  };
  return <>
    <div inert={!!picker}>
      <CurtainEditor game={liveGame} settings={curtain} update={(patch) => { void update(patch).catch((error) => toast(errorText(error), "warn")); }} active={!picker} onClose={onClose}
        onSound={() => setPicker("sound")} onBackdrop={() => setPicker("background")} />
    </div>
    <AnimatePresence>{picker === "sound" && <CurtainSoundPicker key="sound" game={liveGame} current={curtain?.track}
      onApply={(track) => update({ track })} onClose={() => setPicker(undefined)} />}</AnimatePresence>
    {/* Andrea, 11 Dec: the background is picked on the Artwork screen, with its filters, backgrounds only. */}
    {picker === "background" && <ArtPicker game={liveGame} onClose={() => setPicker(undefined)} backdrop={{
      current: curtain?.background, automatic: liveGame.art.launchBackground, apply: async (source) => {
        const background = source ? await saveCurtainBackground(game.id, source) : undefined;
        await update({ background });
        setPicker(undefined);
        return background;
      }, reuse: async (background) => {
        await update({ background });
        setPicker(undefined);
      } }} />}
  </>;
}

function GameThemeSettings({ game, onClose }: MediaProps) {
  const current = useStore((s) => s.settings?.aster?.gameMedia?.[game.id]?.theme);
  const normalize = useStore((s) => gameThemeEffects(s.settings?.aster, current).normalize);
  const surround = useStore((s) => gameThemeEffects(s.settings?.aster, current).surround);
  const existingFolder = useStore((s) => s.settings?.aster?.musicFolder);
  const covered = useStore((s) => s.overlay !== null || s.launching !== null);
  const hidden = usePageHidden();
  const guide = useFirstVisit("game-music");
  const [dialog, setDialog] = useState<Dialog>(null);
  const [preview, setPreview] = useState(false);
  const stopPreview = useCallback(() => setPreview(false), []);
  const [removing, setRemoving] = useState(false);
  const removingRef = useRef(false);
  const [removeError, setRemoveError] = useState("");
  const pendingLocal = useRef<AbortController | null>(null);
  useEffect(() => () => pendingLocal.current?.abort(), []);
  const updateTrack = (patch: Partial<GameTrack>) => {
    if (current) saveGameMedia(game.id, { theme: { ...current, ...patch } });
  };
  async function removeTrack() {
    if (removingRef.current) return;
    removingRef.current = true;
    setRemoving(true);
    setRemoveError("");
    try {
      await persistGameMedia(game.id, { theme: undefined });
      setDialog(null);
    } catch (cause) {
      setRemoveError(errorText(cause));
    } finally {
      removingRef.current = false;
      setRemoving(false);
    }
  }
  const failed = useCallback(() => {
    setPreview(false);
    if (current?.kind === "youtube") setDialog("youtube-preview");
    else toast(t("Could not play this track"), "warn");
  }, [current?.kind]);

  const chooseTrack = () => { setPreview(false); setDialog("local"); };
  const saveLocal = async (path: string | null) => {
    pendingLocal.current?.abort();
    if (!path) {
      pendingLocal.current = null;
      setDialog(null);
      return;
    }
    const request = new AbortController();
    pendingLocal.current = request;
    try {
      const track = await musicFile(path);
      await verifyAudioSource(toSrc(track.path), true, request.signal);
      if (request.signal.aborted) return;
      const separator = Math.max(track.path.lastIndexOf("\\"), track.path.lastIndexOf("/"));
      const folder = separator >= 0 ? track.path.slice(0, separator + 1) : undefined;
      const settings = useStore.getState().settings?.aster?.gameMedia?.[game.id]?.theme;
      await persistGameMedia(game.id, { theme: {
        ...settings, start: settings?.src === track.path ? settings.start : 0, kind: "local", downloaded: false, src: track.path, title: track.title, folder, loop: settings?.loop ?? true,
      } });
    } catch {
      if (!request.signal.aborted) toast(t("Could not play this track"), "warn");
    } finally {
      if (pendingLocal.current === request) {
        pendingLocal.current = null;
        if (!request.signal.aborted) setDialog(null);
      }
    }
  };
  const saveYouTube = async (result: YouTubeResult, mode: "stream" | "download", requestId?: string, signal?: AbortSignal) => {
    const remember = (track: GameTrack) => {
      const current = useStore.getState().settings?.aster?.gameMedia?.[game.id]?.theme;
      return persistGameMedia(game.id, { theme: { ...current, ...track, start: 0, loop: current?.loop ?? true } });
    };
    if (mode === "download") {
      await withThemeDownload(async () => {
        const { path, folder, title } = await downloadYouTubeAudio(result.id, game.id, requestId, signal);
        await verifyAudioSource(await resolveGameAudioSrc(path, folder, true), true, signal);
        if (!signal?.aborted) await remember({ src: path, folder, title, kind: "local", downloaded: true });
      });
    } else {
      await verifyAudioSource((await rememberStream(result.id)).url, false, signal);
      if (!signal?.aborted) await remember({ src: "https://www.youtube.com/watch?v=" + result.id, folder: undefined, title: result.title, kind: "youtube", downloaded: false });
    }
    setPreview(false);
  };
  const audioRows: GameMusicControl[] = [];
  if (current) {
    const volume = current.volume ?? 50;
    audioRows.push(
      { id: "preview", icon: preview ? "pause" : "play", label: t(preview ? "Stop preview" : "Preview"),
        pressed: preview, run: () => setPreview((active) => !active) },
      { id: "volume", icon: "audio", label: t("Track volume"), value: volume + "%",
        slider: { value: volume, set: (next) => updateTrack({ volume: next }) } },
      { id: "start", icon: "clock", label: t("Starts at"),
        value: t("{n} s", { n: current.start ?? 0 }), slider: { value: current.start ?? 0,
          max: Math.max(30, Math.ceil(current.start ?? 0)), step: 1, set: (start) => updateTrack({ start }) } },
      { id: "loop", icon: "libraryRefresh", label: t("Loop"), checked: current.loop ?? true,
        run: () => updateTrack({ loop: !(current.loop ?? true) }) },
      { id: "enabled", icon: "music", label: t("Game theme enabled"), checked: current.enabled !== false,
        run: () => updateTrack({ enabled: current.enabled === false }) },
      { id: "remove", icon: "trash", label: t("Remove audio"), iconOnly: true, run: () => { setPreview(false); setRemoveError(""); setDialog("theme-delete"); } },
    );
  }
  if (current && current.kind !== "youtube" && current.folder && isTauri) audioRows.push(
    { id: "normalize", icon: "startupIntensity", label: t("Normalize volume"), checked: normalize, run: () => updateTrack({ normalize: !normalize }) },
    { id: "surround", icon: "audioWave", label: t("Virtual surround"), checked: surround, run: () => updateTrack({ surround: !surround }) },
  );

  return <>
    {!guide.complete && !covered && !dialog && <FirstVisitGuide steps={GUIDE_STEPS} index={guide.index}
      onAdvance={() => guide.index === GUIDE_STEPS.length - 1 ? guide.finish() : guide.setIndex(guide.index + 1)}
      onBack={() => guide.index > 0 ? guide.setIndex(guide.index - 1) : onClose()} />}
    {preview && current && <GameThemePreview track={current} active={!dialog && !hidden && !covered} onStop={stopPreview} onFailure={failed} />}
    <GameMusicSource game={game} title={t("Game theme")} active={!dialog} visible themeDownloadNotices
      trackTitle={current && (current.title || current.src.split(/[\\/]/).pop())} controls={audioRows}
      onLocal={chooseTrack} onClose={onClose} onYouTube={saveYouTube} onOpenResult={() => setPreview(false)} />
    {dialog === "youtube-preview" && current && <YouTubeThemePreview track={current} onClose={() => setDialog(null)} />}
    {dialog === "theme-delete" && createPortal(<AccountCard role="alertdialog"
      title={t("Delete this track?")} intro={current?.title} busy={removing} feedback={removeError}
      onClose={() => { if (!removingRef.current) setDialog(null); }} actions={[
        { id: "no", icon: "back", label: t("No"), run: () => setDialog(null) },
        { id: "yes", icon: "trash", label: t("Yes"), pending: removing, run: () => void removeTrack() },
      ]} />, document.querySelector(".app") ?? document.body)}
    {dialog === "local" && <FolderPicker mode="audio" initial={current?.folder || existingFolder}
      title={t("Choose an audio file")} onDone={(path) => { void saveLocal(path); }} />}
  </>;
}
