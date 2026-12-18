import { AsterLoader } from "./AsterLoader";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { invoke } from "../asterApi";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { useStore } from "../store";
import { useHints } from "./Hints";
import "./amazon-signin.css";

export type ArtworkAccountProvider = "steamgriddb" | "iidb";

export function ArtworkAccountPanel({ provider, onClose }: {
  provider: ArtworkAccountProvider;
  onClose: (error?: unknown) => void;
}) {
  const [request] = useState(() => crypto.randomUUID());
  const [closing, setClosing] = useState(false);
  const paused = useStore(state => state.overlay === "menu");
  const finish = useRef(onClose);
  finish.current = onClose;
  const opener = useRef(document.activeElement);
  useEffect(() => {
    let mounted = true;
    let started = false;
    queueMicrotask(async () => {
      if (!mounted) return;
      started = true;
      let error: unknown;
      try {
        await invoke("open_artwork_account", { provider, request });
      } catch (reason) { error = reason; }
      started = false;
      if (mounted) {
        finish.current(error);
        requestAnimationFrame(() => {
          if (opener.current instanceof HTMLElement && opener.current.isConnected) opener.current.focus({ preventScroll: true });
        });
      }
    });
    return () => {
      mounted = false;
      if (started) void invoke("close_artwork_account", { request }).catch(() => {});
    };
  }, [provider, request]);
  const close = () => {
    if (closing) return;
    setClosing(true);
    void invoke("close_artwork_account", { request }).catch(() => setClosing(false));
  };
  useInput(action => { if (action === "b") close(); return "silent"; }, Layer.update + 1, !paused);
  useHints([["b", "Back"]], Layer.update + 1, !paused);
  const label = provider === "iidb" ? "iiSU Accounts" : "SteamGridDB";
  return createPortal(<section className="amazon-signin aster-screen-enter" hidden={paused} inert={paused} role="dialog" aria-modal="true" aria-label={label}>
    <div className="amazon-signin-loading"><AsterLoader variant="block" label={t("Loading")} /></div>
  </section>, document.querySelector(".app") ?? document.body);
}
