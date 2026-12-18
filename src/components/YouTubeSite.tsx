import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { errorText, t } from "../i18n";
import { finishAfterYouTubeBackRelease, Layer, useInput, type Action } from "../input";
import { closeYouTubeSite, useStore } from "../store";
import { AsterLoader } from "./AsterLoader";
import "./youtube-site.css";

const priority = Layer.modal + 6;
const siteActions = { up: "up", down: "down", left: "left", right: "right", a: "select", b: "back", lb: "back", x: "playPause" } as const;
type SiteAction = (typeof siteActions)[keyof typeof siteActions];
type Bounds = { x: number; y: number; width: number; height: number };
let lastClose = Promise.resolve();

// Aster zooms its own page independently of Windows DPI. Only the dashboard card
// is positioned by the page. The full TV view always follows the native client.
function relativePreview(frame: Bounds) {
  const { innerWidth: w, innerHeight: h } = window;
  if (!w || !h) return undefined;
  return { x: frame.x / w, y: frame.y / h, width: frame.width / w, height: frame.height / h };
}

export function YouTubeSite({ suspended, preview }: { suspended: boolean; preview?: Bounds }) {
  const videoId = useStore((state) => state.youtubeSiteVideo);
  const dialog = useRef<HTMLElement>(null);
  const retryButton = useRef<HTMLButtonElement>(null);
  const exiting = useRef(false);
  const [generation, reopen] = useState(0);
  const [ready, setReady] = useState(false);
  const [failure, setFailure] = useState("");

  useEffect(() => {
    let active = true;
    let created = false;
    let timeout = 0;
    const cleanup: (() => void)[] = [];
    let cancelExit: (() => void) | undefined;
    function exitAfterRelease() {
      if (exiting.current) return;
      exiting.current = true;
      cancelExit = finishAfterYouTubeBackRelease(() => {
        if (active) closeYouTubeSite();
      });
    }
    const opened = lastClose.then(async () => {
      if (!active) return;
      for (const [event, handler] of [
        ["youtube-viewer-ready", () => {
          window.clearTimeout(timeout);
          setFailure("");
          setReady(true);
        }],
        ["youtube-viewer-exit", exitAfterRelease],
        ["youtube-viewer-error", () => {
          window.clearTimeout(timeout);
          void invoke("set_youtube_site_visible", { visible: false }).catch(() => {});
          setReady(false);
          setFailure(t("Could not open YouTube"));
        }],
      ] as const) {
        const unlisten = await listen(event, () => { if (active) handler(); });
        if (!active) { unlisten(); return; }
        cleanup.push(unlisten);
      }
      if (!active) return;
      timeout = window.setTimeout(() => {
        if (!active) return;
        void invoke("set_youtube_site_visible", { visible: false }).catch(() => {});
        setFailure(t("Could not open YouTube"));
      }, 20_000);
      created = true;
      await invoke("open_youtube_site", { videoId });
    }).catch((error) => {
      window.clearTimeout(timeout);
      if (active) setFailure(errorText(error));
    });
    return () => {
      active = false;
      window.clearTimeout(timeout);
      cancelExit?.();
      exiting.current = false;
      cleanup.forEach((remove) => remove());
      lastClose = opened.then(async () => { if (created) await invoke("close_youtube_site"); }).catch(() => {});
    };
  }, [generation, videoId]);

  useEffect(() => {
    if (suspended) return;
    if (failure) retryButton.current?.focus({ preventScroll: true });
    else if (!ready) dialog.current?.focus({ preventScroll: true });
  }, [failure, ready, suspended]);

  useEffect(() => {
    if (!ready || suspended) return;
    function refit() {
      if (!document.hidden) void invoke("resize_youtube_site").catch(() => {});
    }
    window.addEventListener("focus", refit);
    document.addEventListener("visibilitychange", refit);
    return () => {
      window.removeEventListener("focus", refit);
      document.removeEventListener("visibilitychange", refit);
    };
  }, [ready, suspended]);

  useLayoutEffect(() => {
    if (!ready) return;
    let active = true;
    void invoke("set_youtube_site_visible", { visible: !suspended && !preview, preview: preview && relativePreview(preview) }).catch((error) => {
      if (!active) return;
      setReady(false);
      setFailure(errorText(error));
    });
    return () => { active = false; };
  }, [ready, suspended, preview]);

  function run(action: SiteAction, browserPad: boolean) {
    if (ready) void invoke("youtube_site_action", { action, browserPad }).catch(() => {});
  }

  function retry() {
    setReady(false);
    setFailure("");
    reopen((value) => value + 1);
  }

  useInput((action, _, phase, origin) => {
    if (phase === "release" || exiting.current) return "silent";
    if (action === "b" && !ready) closeYouTubeSite();
    else if (action === "a" && failure) retry();
    else if (Object.hasOwn(siteActions, action)) run(siteActions[action as keyof typeof siteActions], origin === "browserPad");
    return "silent";
  }, priority, !suspended, (action: Action) => ready && ["up", "down", "left", "right"].includes(action));

  return <section ref={dialog} tabIndex={-1} className="youtube-site" data-suspended={suspended || undefined}
    inert={suspended} role="dialog" aria-modal={suspended ? undefined : true} aria-label="YouTube">
    <div className="youtube-site-viewport">
      {failure ? <div className="youtube-site-error" role="alert"><p>{failure}</p>
        <button ref={retryButton} type="button" className="youtube-site-button" onClick={retry}>{t("Retry")}</button></div>
        : !ready && <AsterLoader variant="block" delay={0} label="YouTube" />}
    </div>
  </section>;
}
