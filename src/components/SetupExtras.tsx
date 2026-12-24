import { useEffect, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { legacyHiddenTabs, patchAster } from "../aster";
import { cancelMusicScan, listenMusicScan, musicLibrary, type MusicScanProgress } from "../asterApi";
import { restHeadphoneSong, toggleHeadphoneSong, useHeadphoneSongPaused } from "../headphoneLeak";
import { musicProviders } from "../musicProviders";
import { musicFolders } from "../homeMedia";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { spotifyConnectStatus } from "../spotifyConnect";
import { youtubeMusicStatus } from "../youtubeMusic";
import { useStore } from "../store";
import type { AsterSettings, HomeMedia } from "../types";
import { AsterIcon } from "./AsterIcon";
import { ArtworkSourcesSettings } from "./ArtworkSourcesSettings";
import { FolderPicker, useEmbeddedFolderStage } from "./FolderPicker";
import { MusicImportStage } from "./MusicImport";
import { useHints } from "./Hints";
import { MusicAccount } from "./MusicAccount";
import { MusicScanStatus } from "./MusicScanStatus";
import { SetupStreaming } from "./SetupStreaming";
import { SetupAction } from "./SetupAction";
import { SetupWeather } from "./SetupWeather";
import "./setup-extras.css";
import { AsterLoader } from "./AsterLoader";
import "./setup-music.css";
import "./setup-emulation.css";

export type SetupExtraStep = "music" | "streaming" | "weather" | "artwork" | "iidb";
export function isSetupExtra(step: string): step is SetupExtraStep {
  return step === "music" || step === "streaming" || step === "weather" || step === "artwork" || step === "iidb";
}

type Action = {
  id: string;
  title: string;
  subtitle?: string;
  requirement?: string;
  saved?: string;
  connected?: boolean;
  run: () => void;
};
type MusicConnection = keyof typeof musicProviders;


function mediaPreferences(id: HomeMedia, prefs?: AsterSettings): Partial<AsterSettings> {
  return {
    hiddenTabs: (prefs?.hiddenTabs ?? legacyHiddenTabs(prefs)).filter((tab) => tab !== id),
    ...(id === "music" ? {} : { homeMedia: {
      ...prefs?.homeMedia,
      [id]: { ...prefs?.homeMedia?.[id], shown: true },
    } }),
  };
}

async function persistSetup(update: () => Promise<void>) {
  const previous = useStore.getState().settings;
  const pending = update();
  const attempted = useStore.getState().settings;
  try {
    await pending;
  } catch (reason) {
    if (useStore.getState().settings === attempted) useStore.setState({ settings: previous });
    throw reason;
  }
}

type SetupActions = { onBack: () => void; onNext: () => void };

function MusicFolderStage({ initial, onDone }: { initial: string | null; onDone: (path: string | null) => void }) {
  const present = useIsPresent();
  return <FolderPicker embedded active={present} initial={initial} onDone={onDone} />;
}

export function SetupExtras({ step, onBack, onNext }: SetupActions & { step: SetupExtraStep }) {
  if (step === "streaming") return <SetupStreaming onBack={onBack} onNext={onNext} />;
  if (step === "weather") return <SetupWeather onBack={onBack} onNext={onNext} />;
  if (step === "artwork" || step === "iidb") return <ArtworkSourcesSettings key={step} provider={step === "iidb" ? "iidb" : "steamgriddb"} onClose={onBack} onContinue={onNext} />;
  return <SetupMusic onBack={onBack} onNext={onNext} />;
}

function SetupMusic({ onBack, onNext }: SetupActions) {
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const preferences = useStore((state) => state.settings?.aster);
  const [musicScanning, setMusicScanning] = useState(false);
  const [musicProgress, setMusicProgress] = useState<MusicScanProgress>();
  const [musicCount, setMusicCount] = useState<number | null>(null);
  const [flow, setFlow] = useState<"folder" | MusicConnection | null>(null);
  const [connected, setConnected] = useState<Partial<Record<MusicConnection, boolean>>>({});
  const [selection, setSelection] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const screen = useRef<HTMLElement>(null);
  const lastCard = useRef(0);
  const musicFocus = useRef<MusicConnection | null>(null);
  const musicScan = useRef<{ id: string; close?: () => void; cancelled?: boolean } | undefined>(undefined);
  const songPaused = useHeadphoneSongPaused();
  // Andrea, 22 Dec: while a library is read the whole screen is Aster among the discs, with the bar, as in the
  // search for console games. Aster is in the drawing, so the guide steps aside, and its song rests.
  useEmbeddedFolderStage(musicScanning);
  useEffect(() => {
    restHeadphoneSong(musicScanning);
    return () => restHeadphoneSong(false);
  }, [musicScanning]);
  const cancelScan = () => {
    const scan = musicScan.current;
    if (!scan || scan.cancelled) return;
    scan.cancelled = true;
    void cancelMusicScan(scan.id).catch(() => {});
  };
  const verification = useRef<Record<MusicConnection, number>>({ spotify: 0, youtubeMusic: 0 });
  const folder = preferences?.musicFolder;
  const musicAccount = flow === "spotify" || flow === "youtubeMusic" ? flow : null;

  useEffect(() => () => {
    musicScan.current?.close?.();
    musicScan.current = undefined;
  }, []);

  useEffect(() => {
    if (!present || musicAccount) return;
    let live = true;
    let timer: number | undefined;
    const read = async (provider: MusicConnection, result: Promise<boolean | undefined>) => {
      const before = verification.current[provider];
      try {
        const connected = await result;
        if (live && connected != null && before === verification.current[provider]) {
          setConnected((current) => current[provider] === connected ? current : { ...current, [provider]: connected });
        }
      } catch { /* Retain the last verified status during transient reads. */ }
    };
    const refresh = async () => {
      await Promise.all([
        read("spotify", spotifyConnectStatus().then(status => {
          if (!status || status.state === "discovering" || status.state === "connecting") return undefined;
          return status.state === "connected";
        })),
        read("youtubeMusic", youtubeMusicStatus().then(({ phase }) => phase === "waiting" || phase === "verifying" ? undefined : phase === "connected")),
      ]);
      if (live) timer = window.setTimeout(refresh, 3000);
    };
    void refresh();
    return () => { live = false; window.clearTimeout(timer); };
  }, [musicAccount, present]);

  useEffect(() => {
    if (!present || flow || busy || !musicFocus.current) return;
    const provider = musicFocus.current;
    musicFocus.current = null;
    screen.current?.querySelector<HTMLElement>(`[data-extra-action="${provider}"]`)?.focus({ preventScroll: true });
  }, [busy, flow, present]);

  const perform = async (action: () => Promise<void>) => {
    setError("");
    setBusy(true);
    try { await action(); } catch (reason) { setError(errorText(reason)); }
    finally { setBusy(false); }
  };
  const confirmAccount = (provider: MusicConnection) => {
    verification.current[provider]++;
    setConnected((current) => ({ ...current, [provider]: true }));
    const prefs = useStore.getState().settings?.aster;
    if (prefs?.homeMedia?.[provider]?.shown && !prefs.hiddenTabs?.includes(provider)) return;
    void perform(() => persistSetup(() => patchAster(mediaPreferences(provider, useStore.getState().settings?.aster))));
  };
  const closeAccount = (provider: MusicConnection) => {
    musicFocus.current = provider;
    setFlow(null);
  };
  const chooseFolder = (path: string | null) => {
    setFlow(null);
    if (!path) return;
    musicScan.current?.close?.();
    const scan: { id: string; close?: () => void; cancelled?: boolean } = { id: crypto.randomUUID() };
    musicScan.current = scan;
    setMusicProgress(undefined);
    setMusicScanning(true);
    void perform(async () => {
      try {
        const dispose = await listenMusicScan((progress) => {
          if (musicScan.current !== scan || progress.scanId !== scan.id) return;
          setMusicProgress(progress);
          if (progress.phase === "ready" || progress.phase === "partial") scan.close?.();
        }).catch(() => undefined);
        if (musicScan.current === scan) scan.close = dispose;
        else dispose?.();
        const tracks = await musicLibrary(path, true, scan.id, false, true);
        const prefs = useStore.getState().settings?.aster;
        const folders = musicFolders(prefs);
        const samePath = (value: string) => value.replaceAll("/", "\\").replace(/\\+$/, "").toLocaleLowerCase();
        const existing = folders.find((entry) => samePath(entry.path) === samePath(path));
        const next = existing ? folders : [...folders, {
          id: crypto.randomUUID(), path, name: path.split(/[\\/]/).filter(Boolean).at(-1) ?? t("Music folder"),
        }];
        await persistSetup(() => patchAster({ ...mediaPreferences("music", prefs), musicFolder: existing?.path ?? path, musicFolders: next, musicWelcomeSeen: true }));
        setMusicCount(tracks.length);
      } catch (reason) {
        if (musicScan.current === scan) {
          scan.close?.();
          setMusicProgress(undefined);
        }
        // Cancelled by the player: back to the choices, with nothing to report.
        if (scan.cancelled) return;
        throw reason;
      } finally {
        if (musicScan.current === scan) setMusicScanning(false);
      }
    });
  };
  const title = t("Music");
  const cards: Action[] = [{
      id: "folder", title: t("Local music"), subtitle: t("Choose the folder for your music"),
      saved: folder && musicCount !== 0 ? musicCount === null ? t("Folder saved")
        : t(musicCount === 1 ? "1 track found" : "{n} tracks found", { n: musicCount }) : undefined,
      run: () => setFlow("folder"),
    }, {
      id: "spotify", title: musicProviders.spotify.label, subtitle: t("Pair with Spotify Connect"),
      requirement: t("(Spotify Premium users only)"), connected: connected.spotify,
      run: () => setFlow("spotify"),
    }, {
      id: "youtubeMusic", title: musicProviders.youtubeMusic.label, subtitle: t("Sign in with Google"),
      connected: connected.youtubeMusic,
      run: () => setFlow("youtubeMusic"),
    }];
  const actions: Action[] = [
    ...cards,
    { id: "next", title: t("Continue"), run: onNext },
  ];
  const position = Math.min(selection, actions.length - 1);

  function focusAction(index: number) {
    setSelection(index);
  }
  function select(index: number) {
    focusAction(index);
    actions[index]?.run();
  }
  useEffect(() => {
    screen.current?.querySelector(".is-focused")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [selection]);

  useInput((action) => {
    if (musicScanning) {
      if (action === "b") return cancelScan();
      return "silent";
    }
    if (busy) return "silent";
    if (action === "r3") return toggleHeadphoneSong();
    if (action === "b") return onBack();
    if (action === "y") return onNext();
    if (action === "a") return select(position);
    const cardGrid = screen.current?.querySelector(".setup-extra-cards");
    const columns = cardGrid ? getComputedStyle(cardGrid).gridTemplateColumns.split(" ").length : 1;
    if (columns > 1 && action === "down" && selection < cards.length) {
      lastCard.current = selection;
      return setSelection(cards.length);
    }
    if (columns > 1 && action === "up" && selection >= cards.length) return setSelection(lastCard.current);
    const diff = action === "up" || action === "left" ? -1 : action === "down" || action === "right" ? 1 : 0;
    if (!diff) return "silent";
    const next = position + diff;
    return next >= 0 && next < actions.length ? setSelection(next) : "edge";
  }, Layer.setup + 1, present && !flow);
  useHints(musicScanning ? [["b", "Cancel"]] : busy ? [] : [["a", "Select"], ["b", "Back"], ["y", "Skip", true],
    ["r3", songPaused ? "Resume" : "Pause"]], Layer.setup + 1, present && !flow);

  const actionButton = (action: Action, index: number, body: ReactNode, card = false) => {
    if (!card) return <SetupAction key={action.id} compact={action.id !== "next"} focused={position === index}
      data-extra-action={action.id} disabled={busy || !present} onFocus={() => focusAction(index)}
      onClick={() => select(index)}>{body}</SetupAction>;
    return <button type="button" key={action.id} className={`setup-music-choice ${position === index ? "is-focused" : ""}`}
    data-extra-action={action.id}
    disabled={busy || !present} onFocus={() => focusAction(index)} onClick={() => select(index)}>
    {body}
  </button>;
  };

  const folding = flow === "folder";
  const transition = { duration: reduced ? 0 : .18, ease: "easeOut" as const };
  return <>
    <AnimatePresence mode="wait" initial={false}>
      {folding ? <motion.section key="folder" className="setup-extra setup-music-folder" inert={!present}
        initial={{ opacity: 0, x: reduced ? 0 : 16 }} animate={{ opacity: 1, x: 0 }}
        exit={{ opacity: 0, x: reduced ? 0 : 12 }} transition={transition}>
        <MusicFolderStage initial={folder ?? null} onDone={chooseFolder} />
      </motion.section> : musicScanning ? <motion.section key="scan" className="setup-extra setup-music-scan" inert={!present}
        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition}>
        <MusicImportStage progress={musicProgress} />
      </motion.section> : <motion.section key="overview" className="setup-extra setup-extra-music" aria-label={title}
        inert={!present || folding || !!musicAccount} ref={screen} initial={{ opacity: 0, x: reduced ? 0 : -16 }}
        animate={{ opacity: 1, x: 0 }} exit={{ opacity: 0, x: reduced ? 0 : -12 }} transition={transition}>
      <div className="setup-extra-heading setup-guided-heading">
        <h1>{title}</h1>
        <div className="setup-guide-slot is-music" aria-hidden="true" />
        <div className="setup-guide-say" aria-hidden="true" />
      </div>
      <div className="setup-extra-cards setup-music-choices">
        {cards.map((card, index) => actionButton(card, index, <>
          <span className="setup-music-brand" aria-hidden="true">
            <AsterIcon name={card.id === "folder" ? "music" : card.id} />
          </span>
          <span className="setup-music-copy">
            <strong>{card.title}</strong>
            {/* Request 156: once connected, the requirement takes the description's place, in its type, and
                Connected goes where the saved folder's tick is on the other card. */}
            <span className="setup-music-description">
              <small>{card.connected && card.requirement ? card.requirement : card.subtitle}</small>
            </span>
            <span className="setup-music-detail">
              {card.saved && !busy && <span className="setup-extra-saved"><span aria-hidden="true">✓</span>{card.saved}</span>}
              {card.id === "folder" && musicCount === 0 && <small>{t("No tracks found")}</small>}
              {card.connected
                // Connected reads like a saved music folder: the same green tick and message.
                ? <span className="setup-extra-saved setup-music-connected"><span aria-hidden="true">✓</span>{t("Connected")}</span>
                : card.requirement && <small>{card.requirement}</small>}
            </span>
          </span>
        </>, true))}
      </div>
      {busy && !musicScanning && <span className="setup-extra-status" role="status" aria-label={t("Loading…")}><AsterLoader decorative delay={200} /></span>}
      {error && <p className="setup-extra-status is-error" role="alert">{error}</p>}
      <div className="setup-extra-actions">
        {actionButton(actions[actions.length - 1], actions.length - 1, actions[actions.length - 1].title)}
        <MusicScanStatus progress={musicProgress} waiting={musicScanning} />
      </div>
      </motion.section>}
    </AnimatePresence>
    {present && musicAccount && <MusicAccount provider={musicAccount} startPairing completion="stay"
      onClose={() => closeAccount(musicAccount)} onConnected={() => confirmAccount(musicAccount)} />}
  </>;
}
