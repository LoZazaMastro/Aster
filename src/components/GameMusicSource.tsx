import { sliderJump } from "../rightStick";
import { finishBatchNotice, notifyThemeDownload, type ThemeDownloadNotice } from "../batchCompletion";
import { activityOrigin, rememberActivityOrigin } from "../activityFlights";
import { activityProgress, trackActivityTransfer, type ActivityAction } from "../activityTransfers";
import { cancelCurtainSoundbite } from "../curtainMediaApi";
import { openAsterSettings } from "../settingsRoute";
import { AnimatePresence } from "motion/react";
import { AsterLoader } from "./AsterLoader";
import { AsterSearching } from "./AsterSearching";
import { sliderSound } from "../sound";
import { useEffect, useRef, useState } from "react";
import { onThemeDownloadProgress, searchYouTubeAudio, warmYouTubeAudio, type ThemeDownloadProgress, type YouTubeResult } from "../asterApi";
import { usePageHidden } from "../hooks";
import { rememberStream, youtubeVideoId } from "../gameMedia";
import { failureCode } from "../failureCodes";
import { errorText, locale, t } from "../i18n";
import { Layer, useInput } from "../input";
import { useStore } from "../store";
import { sound } from "../sound";
import type { Game } from "../types";
import { nextCinemaFocus } from "../views/cinemaFocus";
import { AsterIcon } from "./AsterIcon";
import { AsterSearchField } from "./AsterSearchField";
import { GameWorkspace } from "./GameWorkspace";
import { useHints, type Hint } from "./Hints";
import { PanelRowButton, type PanelRow } from "./PanelList";
import { BatchDialog } from "./BatchDialog";
import { InlineKeyboard } from "./InlineKeyboard";
import { SetupScroll } from "./SetupScroll";
import { VolumeSlider } from "./VolumeSlider";
import { YouTubeThemePreview, useYouTubeAudioPreview } from "./YouTubeThemePreview";
import "./game-music-source.css";

type Method = "stream" | "download";
const actions = ["preview", "stream", "download"] as const;
type ResultAction = typeof actions[number];
const soundbiteActions: readonly ResultAction[] = ["preview", "download"];
const targetId = (id: string, action: ResultAction) => `video-${id}-${action}`;
export type GameMusicControl = PanelRow & { icon: string; checked?: boolean; pressed?: boolean;
  iconOnly?: boolean; slider?: { value: number; max?: number; step?: number; set: (value: number) => void } };
type SoundbiteSource = {
  initialQuery: string;
  search: (term: string, signal: AbortSignal) => Promise<YouTubeResult[]>;
  download: (id: string, requestId: string) => Promise<void>;
  previewId?: string;
  preview: (id: string) => void;
  stop: () => void;
  credentialVersion: number;
};
const artwork = (id: string) => `https://i.ytimg.com/vi/${id}/mqdefault.jpg`;

function durationText(duration?: number | null) {
  if (duration == null || !Number.isFinite(duration) || duration <= 0) return undefined;
  const seconds = Math.floor(duration);
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}

function downloadSize(bytes: number) {
  const mb = bytes >= 1_000_000;
  return new Intl.NumberFormat(locale(), { style: "unit", unit: mb ? "megabyte" : "kilobyte", maximumFractionDigits: 1 })
    .format(bytes / (mb ? 1_000_000 : 1000));
}

export function GameMusicSource({ game, title, active, visible = active, trackTitle, controls = [], onLocal, onClose, onYouTube, onOpenResult,
  themeDownloadNotices = false, soundbite, busy = false }: {
  game?: Game;
  title: string;
  active: boolean;
  visible?: boolean;
  trackTitle?: string;
  controls?: GameMusicControl[];
  onLocal: () => void;
  onClose: () => void;
  onOpenResult?: () => void;
  themeDownloadNotices?: boolean;
  busy?: boolean;
} & ({ soundbite: SoundbiteSource; onYouTube?: never } | {
  soundbite?: never;
  onYouTube: (result: YouTubeResult, mode: Method, requestId?: string, signal?: AbortSignal) => Promise<void>;
})) {
  // Andrea, 14 Dec: the soundbite search runs by itself on entry, as the one for game themes does.
  const [request, setRequest] = useState(() => ({ text: soundbite ? soundbite.initialQuery.trim()
    : game ? `${[...game.name].slice(0, 156).join("")} OST` : "" }));
  const [query, setQuery] = useState(soundbite?.initialQuery ?? request.text);
  const [results, setResults] = useState<YouTubeResult[]>();
  const [searchError, setSearchError] = useState("");
  const [saveError, setSaveError] = useState("");
  const [saving, setSaving] = useState(false);
  const [download, setDownload] = useState<{ title: string; progress?: ThemeDownloadProgress; outcome?: "done" | "failed"; error?: string } | null>(null);
  const [editing, setEditing] = useState(false);
  const [focus, setFocus] = useState(() => controls.find(({ id }) => id === "preview")?.id ?? "search");
  const [adjusting, setAdjusting] = useState(false);
  const searchField = useRef<HTMLInputElement>(null);
  const workspace = useRef<HTMLDivElement>(null);
  const savingRef = useRef(false);
  const mounted = useRef(true);
  const controller = useRef<AbortController | null>(null);
  const [canceling, setCanceling] = useState(false);
  // Sent to the background: the dialog closes, the page can be left, and the download carries on
  // and says how it went with a notification.
  const background = useRef(false);
  const downloadNotice = useRef<(ThemeDownloadNotice & { announced: boolean }) | null>(null);
  function announceBackgroundDownload() {
    const notice = downloadNotice.current;
    if (!background.current || !notice || notice.announced || controller.current?.signal.aborted) return;
    notice.announced = true;
    notifyThemeDownload(notice, "pending");
  }
  function downloadInBackground() {
    if (!controller.current || controller.current.signal.aborted) return;
    background.current = true;
    setDownload(null);
    setSaving(false);
  }
  function cancelDownload() {
    if (!controller.current || controller.current.signal.aborted) return;
    if (mounted.current) setCanceling(true);
    controller.current.abort();
  }
  const pendingDownload = useRef<string | undefined>(undefined);
  const resultColumn = useRef<ResultAction>("preview");
  const listOrigin = useRef("search");
  const hidden = usePageHidden();
  const covered = useStore((state) => state.overlay !== null || state.launching !== null);
  const master = useStore((state) => state.settings?.aster?.gameThemeVolume);
  const backgroundVolume = useStore((state) => state.settings?.aster?.interfaceMusic?.volume);
  const preview = useYouTubeAudioPreview(!soundbite && active && !hidden && !covered && !saving, game ? master : backgroundVolume ?? 28);
  const previewing = preview.phase === "loading" || preview.phase === "playing";
  const fallback = preview.phase === "error" && preview.id ? results?.find(result => result.id === preview.id) : undefined;
  const resultActions = soundbite ? soundbiteActions : actions;
  const findResults = soundbite?.search ?? searchYouTubeAudio;
  const credentialVersion = soundbite?.credentialVersion;
  const searchLabel = t(soundbite ? "Search iiDB soundbites" : "Search on YouTube");
  const stopPreview = soundbite?.stop ?? preview.stop;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (background.current) announceBackgroundDownload();
      else controller.current?.abort();
    };
  }, []);
  useEffect(() => {
    if (!request.text) return;
    setResults(undefined);
    setSearchError("");
    const direct = !soundbite && youtubeVideoId(request.text);
    if (direct) {
      setResults([{ id: direct, title: "YouTube" }]);
      setFocus(targetId(direct, "preview"));
      return;
    }
    const lookup = new AbortController();
    void findResults(request.text, lookup.signal).then((items) => {
      if (!lookup.signal.aborted) setResults([...new Map(items.map((item) => [item.id, item])).values()]);
    }, (error) => {
      if (lookup.signal.aborted) return;
      setResults([]);
      setSearchError(errorText(error));
    });
    return () => lookup.abort();
  }, [request, findResults, credentialVersion]);

  async function choose(result: YouTubeResult, mode: Method, button: HTMLButtonElement) {
    if (savingRef.current) return;
    savingRef.current = true;
    const origin = activityOrigin(button);
    onOpenResult?.();
    stopPreview();
    setSaving(true);
    setSaveError("");
    const trackedDownload = !soundbite && mode === "download";
    let stopListening: (() => void) | undefined;
    let transfer: ReturnType<typeof trackActivityTransfer> | undefined;
    let soundbiteCancelled = false;
    try {
      const requestId = mode === "download" ? crypto.randomUUID() : undefined;
      if (trackedDownload) {
        background.current = false;
        controller.current = new AbortController();
        setCanceling(false);
        pendingDownload.current = requestId;
        downloadNotice.current = themeDownloadNotices && game && requestId ? { requestId, gameId: game.id, title: result.title, announced: false } : null;
        setDownload({ title: result.title });
      }
      if (requestId) {
        const jobId = `${soundbite ? "soundbite" : "theme"}:${requestId}`;
        let stopping = false;
        let lastRate: { received: number; at: number } | undefined;
        let phase: ThemeDownloadProgress["phase"] = "downloading";
        const action: ActivityAction = { kind: "cancel", run: async () => {
          if (stopping || phase === "saving") return;
          if (!soundbite) { cancelDownload(); return; }
          markStopping();
          try { soundbiteCancelled = await cancelCurtainSoundbite(requestId); }
          catch (error) { stopping = false; reportPhase(); throw error; }
          if (!soundbiteCancelled) {
            stopping = false;
            reportPhase();
          }
        } };
        const markStopping = () => {
          stopping = true;
          transfer?.update({ state: "stopping", secondary: t("Canceling…"), action: undefined });
        };
        const reportPhase = () => {
          if (stopping) return;
          transfer?.update({ state: phase === "downloading" ? "running" : "processing",
            secondary: t(phase === "downloading" ? "Downloading…" : "Processing audio…"),
            action: phase === "saving" ? undefined : action });
        };
        const controllerForThisDownload = controller.current;
        transfer = trackActivityTransfer({ id: jobId, kind: soundbite ? "soundbite" : "theme",
          title: result.title, gameId: game?.id, icon: soundbite ? "game-soundbites-download" : "game-themes-download",
          image: game?.art.squareCover?.[0] ?? game?.art.cover[0],
          state: "queued", action: soundbite ? undefined : action,
          open: () => game ? useStore.setState({ detailsId: game.id, overlay: null }) : openAsterSettings("audio") });
        if (origin) rememberActivityOrigin(jobId, origin);
        controllerForThisDownload?.signal.addEventListener("abort", markStopping, { once: true });
        stopListening = await onThemeDownloadProgress((progress) => {
          if (progress.requestId !== requestId) return;
          phase = progress.phase;
          reportPhase();
          if (!stopping) {
            const at = performance.now();
            const speed = phase === "downloading" && lastRate && at > lastRate.at && progress.received > lastRate.received
              ? (progress.received - lastRate.received) * 1000 / (at - lastRate.at) : undefined;
            lastRate = { received: progress.received, at };
            transfer?.update({ progress: phase === "downloading" ? activityProgress(progress.received, progress.total, "bytes") : undefined, speed });
          }
          if (trackedDownload && mounted.current && !background.current && progress.requestId === pendingDownload.current) {
            setDownload({ title: result.title, progress });
          }
        }).catch(() => undefined);
        if (trackedDownload && !mounted.current && !background.current) return;
      }
      controller.current?.signal.throwIfAborted();
      if (soundbite) {
        if (requestId) await soundbite.download(result.id, requestId);
      }
      else await onYouTube(result, mode, requestId, controller.current?.signal);
      if (trackedDownload && background.current) {
        const notice = downloadNotice.current;
        if (notice) notifyThemeDownload(notice, "complete");
        else finishBatchNotice(result.title, false, "complete");
      }
      else if (trackedDownload && mounted.current) {
        setDownload({ title: result.title, outcome: "done" });
        sound.success();
      }
    } catch (error) {
      if (controller.current?.signal.aborted || soundbiteCancelled || soundbite && failureCode(String(error)) === "theme.download_cancelled") {
        if (mounted.current) { setDownload(null); setSaving(false); }
        savingRef.current = false;
        return;
      }
      if (trackedDownload && background.current) {
        const notice = downloadNotice.current;
        const message = errorText(error instanceof Error ? error.message : error);
        if (notice) notifyThemeDownload(notice, "error", message);
        else finishBatchNotice(result.title, false, "error", message);
      } else if (mounted.current) {
        const message = errorText(error instanceof Error ? error.message : error);
        setSaveError(message);
        if (trackedDownload) setDownload({ title: result.title, outcome: "failed", error: message });
      }
    } finally {
      controller.current = null;
      pendingDownload.current = undefined;
      downloadNotice.current = null;
      stopListening?.();
      transfer?.finish();
      if (!trackedDownload || !mounted.current || background.current) {
        savingRef.current = false;
        if (mounted.current) setSaving(false);
      }
    }
  }

  useEffect(() => {
    if (!download?.outcome) return;
    const timer = window.setTimeout(() => {
      setDownload(null);
      savingRef.current = false;
      setSaving(false);
    }, download.outcome === "done" ? 1400 : 2400);
    return () => window.clearTimeout(timer);
  }, [download?.outcome]);

  function search(text: string) {
    const term = [...text.trim()].slice(0, 160).join("");
    if (!term || (term === request.text && !searchError)) return;
    stopPreview();
    setQuery(term);
    setSaveError("");
    setResults(undefined);
    setSearchError("");
    setRequest({ text: term });
  }

  const pageActive = active && visible && !saving && !busy && !editing && !fallback;
  // The proof page and the extractor's first steps start when the panel opens, not on the first Play.
  useEffect(() => {
    if (!soundbite && active) void warmYouTubeAudio();
  }, [active]);
  // The row the focus rests on has its address found ahead of time, one row at a time so a quick
  // scroll down the list never queues work ahead of the Play the user presses.
  const prefetch = useRef<{ busy: boolean; wanted?: string }>({ busy: false });
  const focusedResult = soundbite ? undefined : results?.find(({ id }) => resultActions.some(action => targetId(id, action) === focus))?.id;
  useEffect(() => {
    const state = prefetch.current;
    state.wanted = undefined;
    if (!focusedResult || !pageActive) return;
    const run = () => {
      if (state.busy || !state.wanted || !mounted.current) return;
      const id = state.wanted;
      state.wanted = undefined;
      state.busy = true;
      void rememberStream(id).catch(() => undefined).finally(() => { state.busy = false; run(); });
    };
    const timer = window.setTimeout(() => { state.wanted = focusedResult; run(); }, 400);
    return () => window.clearTimeout(timer);
  }, [focusedResult, pageActive]);
  const focusAvailable = focus === "search" || focus === "track" || controls.some(({ id }) => id === focus) || results?.some(({ id }) => resultActions.some(action => targetId(id, action) === focus));
  const targets = () => Array.from(workspace.current?.querySelectorAll<HTMLElement>("[data-game-music-target]:not(:disabled)") ?? []);
  const moveTo = (target: HTMLElement) => {
    const id = target.dataset.gameMusicTarget;
    if (!id) return;
    setFocus(id);
    if (target === searchField.current) {
      const previous = document.activeElement;
      if (previous instanceof HTMLElement && previous !== target && workspace.current?.contains(previous)) previous.blur();
    } else target.focus({ preventScroll: true });
    if (target.dataset.trackAction) target.closest(".game-music-result")?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
  };
  useEffect(() => {
    if (!pageActive) return;
    const target = targets().find((node) => node.dataset.gameMusicTarget === focus) ?? searchField.current;
    if (target) moveTo(target);
    if (!focusAvailable) setAdjusting(false);
  }, [pageActive, focusAvailable]);
  const editSearch = () => { soundbite?.stop(); setFocus("search"); setAdjusting(false); setEditing(true); };
  const slider = controls.find(({ id }) => id === focus)?.slider;
  useInput((action, repeat) => {
    if (saving || busy) return "silent";
    if (action === "b") {
      if (adjusting) return setAdjusting(false);
      announceBackgroundDownload();
      return onClose();
    }
    if (action === "y") return editSearch();
    const nodes = targets();
    const current = nodes.find((node) => node.dataset.gameMusicTarget === focus) ?? searchField.current;
    if (!current) return "edge";
    if (action === "a") {
      if (repeat) return "silent";
      if (current === searchField.current) return editSearch();
      return current.click();
    }
    if (adjusting && slider && (action === "left" || action === "right" || action === "lb" || action === "rb")) {
      const next = sliderJump(action, slider.value, 0, slider.max, slider.step) ?? Math.max(0, Math.min(slider.max ?? 100, slider.value + (action === "left" ? -1 : 1) * (slider.step ?? 1)));
      if (next !== slider.value) { sliderSound(slider.value, next, slider.max); slider.set(next); }
      return "silent";
    }
    if (action === "up" || action === "down" || action === "left" || action === "right") {
      const column = current.dataset.trackAction as ResultAction | undefined;
      let next: HTMLElement | undefined;
      if (column && results) {
        const row = Number(current.dataset.trackIndex);
        const nextRow = row + (action === "down" ? 1 : action === "up" ? -1 : 0);
        const nextColumn = resultActions[resultActions.indexOf(column) + (action === "right" ? 1 : action === "left" ? -1 : 0)];
        const id = nextRow < 0 ? listOrigin.current : results[nextRow] && nextColumn ? targetId(results[nextRow].id, nextColumn) : undefined;
        next = nodes.find(node => node.dataset.gameMusicTarget === id);
      } else if (action === "down" && (focus === "search" || focus === "track") && results?.length) {
        listOrigin.current = focus;
        next = nodes.find(node => node.dataset.gameMusicTarget === targetId(results[0].id, resultColumn.current));
      } else next = nextCinemaFocus(nodes.filter(node => !node.dataset.trackAction), current, action);
      if (!next) return "edge";
      setAdjusting(false);
      return moveTo(next);
    }
    return false;
  }, Layer.modal, active && visible && !editing && !fallback);
  const hints: Hint[] = [
    ...(adjusting && slider ? [["dpad", "Adjust"] as Hint] : []),
    ["a", focus === "search" || slider && !adjusting ? "Edit" : adjusting ? "Done" : "Select"],
    ["y", "Search"], ["b", adjusting ? "Done" : "Back"],
  ];
  useHints(hints, Layer.modal, pageActive);
  const bind = (id: string) => ({
    "data-game-music-target": id,
    "data-guide-target": `row-${id}`,
    onFocus: () => {
      if (id !== focus) setAdjusting(false);
      setFocus(id);
    },
  });
  const searchStatus = !request.text ? "" : searchError || (!results
    ? t(soundbite ? "Searching iiDB…" : "Searching…")
    : results.length === 0 ? t(soundbite ? "No iiDB soundbites found" : "No tracks found") : "");
  const progress = download?.progress;
  return <>
    <div hidden={!visible} inert={!active || saving || busy || !!fallback}>
      <GameWorkspace game={game} title={title} className="game-music-source" entryKey={visible && (soundbite || active) ? title : null}>
        <div className="game-music-layout" ref={workspace}>
          {trackTitle && (game ? <h2 className="game-music-current" aria-label={t("Current track") + " · " + trackTitle}>{trackTitle}</h2>
            : <p className="game-music-status">{t("Current track")} · {trackTitle}</p>)}
          {controls.length > 0 && <div className="game-music-controls">
            {controls.map((control) => <div key={control.id} className="game-music-control" data-slider={!!control.slider || undefined}
              data-adjusting={!!control.slider && pageActive && focus === control.id && adjusting || undefined}>
              {control.iconOnly ? <button type="button" className={`game-music-action${pageActive && focus === control.id ? " is-focused" : ""}`}
                disabled={control.disabled} aria-label={control.label} {...bind(control.id)} onClick={control.run}>
                <AsterIcon name={control.icon} /><span role="tooltip">{control.label}</span>
              </button> : <PanelRowButton row={control.checked === undefined ? control : {
                ...control, value: <span className={`switch${control.checked ? " on" : ""}`} aria-hidden="true"><span /></span>,
              }} leading={<AsterIcon name={control.icon} />}
                role={control.checked === undefined ? undefined : "switch"} aria-checked={control.checked}
                aria-pressed={control.slider ? adjusting && focus === control.id : control.pressed}
                focused={pageActive && focus === control.id && !(adjusting && control.slider)} {...bind(control.id)}
                onClick={() => {
                  setFocus(control.id);
                  if (control.slider) setAdjusting((current) => !current);
                  else { setAdjusting(false); control.run?.(); }
                }} />}
              {control.slider && <VolumeSlider label={control.label} value={control.slider.value} max={control.slider.max} step={control.slider.step ?? 1}
                data-aster-navigation focused={pageActive && focus === control.id && adjusting}
                directFocused={pageActive && !covered && !control.disabled && focus === control.id}
                onFocus={() => { setFocus(control.id); setAdjusting(true); }} onChange={control.slider.set} />}
            </div>)}
          </div>}
          <div className="game-music-search">
            <AsterSearchField ref={searchField} value={query} aria-label={searchLabel} placeholder={searchLabel}
              focused={pageActive && focus === "search"} maxLength={160} {...bind("search")}
              onChange={(event) => setQuery(event.target.value)} submitLabel={searchLabel} submit={() => { setEditing(false); search(query); }} />
            <PanelRowButton row={{ label: t("Choose an audio file") }} leading={<AsterIcon name="folderMusic" />}
              focused={pageActive && focus === "track"} {...bind("track")} onClick={onLocal} />
          </div>
          <AnimatePresence>{request.text && !results && !searchError &&
            <AsterSearching key="searching" className="game-music-status" caption={searchStatus} />}</AnimatePresence>
          {searchStatus && !(request.text && !results && !searchError) && <p role="status" className="game-music-status">{searchStatus}</p>}
          {(busy || saving && !download) && <p className="game-music-status"><AsterLoader delay={200} /></p>}
          {saveError && <p className="game-music-status" role="alert">{saveError}</p>}
          {preview.phase === "error" && <p className="game-music-status" role="alert">{preview.error}</p>}
          {!!results?.length && <SetupScroll className="aster-list game-music-results" frameClassName="is-panel-list game-music-results-frame" label={searchLabel}>
            {results.map((result, index) => <div key={result.id} className="game-music-result" role="group" aria-label={result.title}>
              {soundbite ? <span className="game-music-result-art" aria-hidden="true"><AsterIcon name="audioWave" /></span>
                : <img src={artwork(result.id)} alt="" />}
              <div className="game-music-result-copy"><strong>{result.title}</strong>
                <small>{[result.uploader, durationText(result.duration)].filter(Boolean).join(" · ")}</small>
              </div>
              <div className="game-music-actions">{resultActions.map(action => {
                const id = targetId(result.id, action);
                const playing = soundbite ? soundbite.previewId === result.id : preview.id === result.id && previewing;
                const waiting = action === "preview" && !soundbite && preview.id === result.id && preview.phase === "loading";
                const label = t(action === "preview" ? playing ? (soundbite ? "Stop preview" : "Pause preview") : "Preview"
                  : action === "stream" ? "Assign streaming" : "Download audio");
                return <button type="button" key={action} className={`game-music-action${pageActive && focus === id ? " is-focused" : ""}`}
                  {...bind(id)} data-track-action={action} data-track-index={index} aria-label={label}
                  aria-pressed={action === "preview" ? playing : undefined} aria-busy={waiting || undefined} onFocus={() => { resultColumn.current = action; setFocus(id); setAdjusting(false); }}
                  onClick={(event) => {
                    if (action === "preview") { onOpenResult?.(); setSaveError(""); (soundbite?.preview ?? preview.toggle)(result.id); }
                    else void choose(result, action, event.currentTarget);
                  }}>
                  {waiting ? <AsterLoader decorative delay={150} size="max(16px, 1.45rem)" />
                    : <AsterIcon name={action === "preview" ? playing ? "pause" : "play" : action === "stream" ? "youtube" : "download"} />}
                  <span role="tooltip">{label}</span>
                </button>;
              })}</div>
            </div>)}
          </SetupScroll>}
        </div>
      </GameWorkspace>
    </div>
    {active && fallback && <YouTubeThemePreview track={{src: "https://www.youtube.com/watch?v=" + fallback.id, title: fallback.title, loop: false}} reason={preview.error} onClose={preview.stop} />}
    {active && download && <BatchDialog title={download.title} completed={download.outcome === "done"} error={download.error} status={canceling ? t("Canceling…") : download.outcome ? "" : t(progress?.phase === "processing" ? "Processing audio…" : "Downloading…")}
      progress={download.outcome ? undefined : progress?.phase === "downloading" && progress.total ? { done: Math.min(progress.received, progress.total), total: progress.total } : true}
      summary={progress && [downloadSize(progress.received), ...(progress.total ? [downloadSize(progress.total)] : [])].join(" / ")}
      busy={canceling || !!download.outcome} actions={download.outcome ? [] : [
        { id: "background", icon: "back", label: t("Continue in background"), run: downloadInBackground },
        { id: "cancel", icon: "cancel", label: t("Cancel"), run: cancelDownload },
      ]} backLabel={download.outcome ? undefined : "Continue in background"} onClose={download.outcome ? () => {} : downloadInBackground} />}
    {active && editing && <InlineKeyboard search field={searchField} value={query} onChange={setQuery} maxLength={160}
      onCancel={() => setEditing(false)} onConfirm={(text) => {
        setEditing(false);
        if (text) search(text);
      }} />}
  </>;
}
