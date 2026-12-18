import { AsterLoader } from "./AsterLoader";
import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { createPortal } from "react-dom";
import { invoke } from "../asterApi";
import { Layer, useInput } from "../input";
import { t } from "../i18n";
import { useStore } from "../store";
import { useHints } from "./Hints";
import "./amazon-signin.css";

export function AmazonLoginPanel() {
  const mounted = useRef(false);
  const [closing, setClosing] = useState(false);
  const [visible, setVisible] = useState(true);
  const paused = useStore(state => state.overlay === "menu");
  const cancel = () => {
    if (closing) return;
    setClosing(true);
    void invoke("amazon_login_cancel").catch(() => setClosing(false));
  };
  useEffect(() => {
    mounted.current = true;
    const stop = listen("amazon-login-page-closed", () => setVisible(false));
    return () => {
      void stop.then(unlisten => unlisten()).catch(() => {});
      mounted.current = false;
      queueMicrotask(() => { if (!mounted.current) void invoke("amazon_login_cancel").catch(() => {}); });
    };
  }, []);
  useInput(action => { if (action === "b") cancel(); return "silent"; }, Layer.update + 1, visible && !paused);
  useHints([["b","Cancel"]], Layer.update + 1, visible && !paused);
  if (!visible) return null;
  return createPortal(<section className="amazon-signin aster-screen-enter" hidden={paused} inert={paused} role="dialog" aria-modal="true" aria-label={t("Sign in to {service}",{service:"Amazon Games"})}>
    <div className="amazon-signin-loading"><AsterLoader variant="block" label={t("Loading")} /></div>
  </section>, document.querySelector(".app") ?? document.body);
}
