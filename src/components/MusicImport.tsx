import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api } from "../api";
import { cancelMusicScan, listenMusicScan, musicLibrary, type MusicScanProgress } from "../asterApi";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { usePanelEntry } from "../panelMotion";
import { AsterProgress } from "./AsterProgress";
import { EmulationIntroArt } from "./EmulationIntroArt";
import { useHints } from "./Hints";
import { musicScanStep } from "./MusicScanStatus";
import "./setup-emulation.css";

/** A music library being read: Aster among the discs and the bar, as in the search for console games. */
export function MusicImportStage({ progress }: { progress?: MusicScanProgress }) {
  const step = musicScanStep(progress);
  return <div className="setup-emulation-scan">
    <div className="setup-emulation-scan-art"><EmulationIntroArt /></div>
    <div className="setup-emulation-scan-copy">
      <h1 className="setup-title">{t("Local music")}</h1>
      <AsterProgress label={step.label} value={step.value} total={step.total} />
      <p className="setup-emulation-scan-status" role="status">{step.label}</p>
    </div>
  </div>;
}

/** Settings › Music › Add a folder: the folder just added is read on the whole screen, with B to cancel. */
export function MusicFolderImport({ path, onClose }: { path: string; onClose: () => void }) {
  const animateEntry = usePanelEntry();
  const [progress, setProgress] = useState<MusicScanProgress>();
  const scan = useRef({ id: crypto.randomUUID(), cancelled: false });
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const { id } = scan.current;
    let live = true;
    let dispose: (() => void) | undefined;
    void (async () => {
      dispose = await listenMusicScan((event) => { if (live && event.scanId === id) setProgress(event); }).catch(() => undefined);
      if (!live) { dispose?.(); return; }
      try {
        const tracks = await musicLibrary(path, true, id, false, true);
        api.log("info", `music import: folder read from Settings, ${tracks.length} tracks`);
      } catch (reason) {
        api.log(scan.current.cancelled ? "info" : "warn", "music import: " + (scan.current.cancelled ? "cancelled by the player" : "not read: " + String(reason)));
      }
      dispose?.();
      window.dispatchEvent(new Event("aster:music-library-refreshed"));
      if (live) close.current();
    })();
    return () => {
      live = false;
      dispose?.();
      // Closed from outside while reading: the reading goes on, and the activity menu shows it.
    };
  }, [path]);
  const cancel = () => {
    if (scan.current.cancelled) return;
    scan.current.cancelled = true;
    void cancelMusicScan(scan.current.id).catch(() => {});
  };
  useInput((action) => {
    if (action === "b") return cancel();
    return "silent";
  }, Layer.setup + 1, true);
  useHints([["b", "Cancel"]], Layer.setup + 1, true);
  const shell = document.querySelector(".app");
  const content = <div className={"setup setup-emulation-settings" + (animateEntry ? " aster-screen-enter" : "")} role="dialog" aria-modal="true"
    data-settings-dialog-surface aria-label={t("Local music")}>
    <div className="setup-step is-emulation"><div className="setup-emulation"><MusicImportStage progress={progress} /></div></div>
  </div>;
  return shell ? createPortal(content, shell) : content;
}
