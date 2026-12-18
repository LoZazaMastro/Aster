import { AsterLoader } from "./AsterLoader";
import { backdropDismiss } from "./backdropDismiss";
import { motion } from "motion/react";
import { useState } from "react";
import { api } from "../api";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { panelEntry, usePanelEntry } from "../panelMotion";
import { toast } from "../store";
import { useHints } from "./Hints";
import { TextPrompt } from "./TextPrompt";

type Step = "open" | "paste" | "type" | "disconnect";

const ICONS: Record<Step, React.ReactNode> = {
  open: <path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />,
  paste: <><rect x="6" y="4" width="12" height="17" rx="2" /><path d="M9 4V3h6v1M9 10h6M9 14h6" /></>,
  type: <><rect x="2.5" y="6" width="19" height="12" rx="2" /><path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M7 14h10" /></>,
  disconnect: <path d="M15 4h4v16h-4M10 8l-4 4 4 4M6 12h10" />,
};

/**
 * Connecting a service by API key, built for a gamepad: open the provider's page in the
 * browser, copy the key there, come back and paste. Typing stays as a fallback.
 */
export function KeyFlow({
  service,
  title,
  intro,
  howTo,
  url,
  site,
  status,
  successMessage,
  connected,
  onSubmit,
  onDisconnect,
  onClose,
}: {
  service: string;
  title: string;
  intro: string;
  howTo: string[];
  url: string;
  site: string;
  status?: string;
  successMessage?: string;
  connected: boolean;
  onSubmit: (key: string) => Promise<void>;
  onDisconnect?: () => Promise<void>;
  onClose: () => void;
}) {
  const animateEntry = usePanelEntry();
  const steps: Step[] = ["open", "paste", "type", ...(connected && onDisconnect ? (["disconnect"] as Step[]) : [])];
  const [index, setIndex] = useState(connected ? 1 : 0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [typing, setTyping] = useState(false);

  const submit = async (key: string) => {
    if (!key.trim()) return setError(t("The clipboard is empty. Copy the key first."));
    setBusy(true);
    setError(null);
    try {
      await onSubmit(key.trim());
      toast(successMessage ?? t("{service} connected", { service }), "good");
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const run = async (step: Step) => {
    if (busy) return;
    if (step === "open") {
      await api.openUrl(url).catch((e) => setError(errorText(e)));
      toast(t("Opened {site} in the browser. Copy the key there, then come back.", { site }));
    } else if (step === "paste") {
      submit(await api.readClipboard().catch(() => ""));
    } else if (step === "type") {
      setTyping(true);
    } else if (step === "disconnect" && onDisconnect) {
      await onDisconnect();
      toast(t("{service} disconnected", { service }));
      onClose();
    }
  };

  const label: Record<Step, string> = {
    open: t("Open {site}", { site }),
    paste: busy ? t("Checking the key…") : t("Paste key from clipboard"),
    type: t("Type the key"),
    disconnect: t("Disconnect {service}", { service }),
  };

  useInput(
    (a) => {
      if (busy) return "silent";
      if (a === "b") return onClose();
      if (a === "up") return index > 0 ? setIndex(index - 1) : "edge";
      if (a === "down") return index < steps.length - 1 ? setIndex(index + 1) : "edge";
      if (a === "a") return void run(steps[index]);
      return "silent";
    },
    Layer.modal,
    !typing,
  );
  useHints([["a", "Select"], ["b", "Close"]], Layer.modal, !typing);

  return (
    <div className="keyflow" {...backdropDismiss(() => { if (!typing && !busy) onClose(); })}>
      <motion.div className="keyflow-card" {...panelEntry(animateEntry)}>
        <div className="eyebrow">{service}</div>
        <h2 className="keyflow-title">{title}</h2>
        <p className="keyflow-intro">{intro}</p>
        <ol className="keyflow-howto">
          {howTo.map((h) => (
            <li key={h}>{h}</li>
          ))}
        </ol>
        {status && <div className={`keyflow-status ${connected ? "ok" : ""}`}>{status}</div>}
        <div className="keyflow-steps">
          {steps.map((s, n) => (
            <button
              key={s}
              className={`keyflow-step ${n === index ? "is-focused" : ""} ${s === "disconnect" ? "danger" : ""}`}
              onClick={() => {
                setIndex(n);
                run(s);
              }}
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                {ICONS[s]}
              </svg>
              {label[s]}
              {busy && s === "paste" && <AsterLoader decorative className="is-trailing" />}
            </button>
          ))}
        </div>
        {error && <div className="keyflow-error">{error}</div>}
      </motion.div>
      {typing && (
        <TextPrompt
          title={t("{service} key", { service })}
          hint={t("Type or paste")}
          initial=""
          onDone={(v) => {
            setTyping(false);
            if (v) submit(v);
          }}
        />
      )}
    </div>
  );
}
