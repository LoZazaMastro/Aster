import { useEffect, useMemo, useRef, useState } from "react";
import { useIsPresent } from "motion/react";
import qrcode from "qrcode-generator";
import { api, isTauri } from "../api";
import { legacyHiddenTabs, patchAster } from "../aster";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { toast, useStore } from "../store";
import { useHints } from "./Hints";
import { SetupAction } from "./SetupAction";
import { useStremioPairing } from "./StremioLink";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import "./setup-streaming.css";

const STREMIO_WEB = "https://web.stremio.com/";

export function SetupStreaming({ onBack, onNext }: { onBack: () => void; onNext: () => void }) {
  const present = useIsPresent();
  const [focus, setFocus] = useState<"connect" | "next">("next");
  const nextButton = useRef<HTMLButtonElement>(null);
  const connectButton = useRef<HTMLButtonElement>(null);
  const [dismissHover, setDismissHover] = useState(false);
  const { ticket, linked, checking, busy, message, waitingOnSite, begin, open } = useStremioPairing({
    active: present, auto: isTauri,
    onLinked: () => {
      const prefs = useStore.getState().settings?.aster;
      const hidden = prefs?.hiddenTabs ?? legacyHiddenTabs(prefs);
      void patchAster({
        hiddenTabs: hidden.filter((id) => id !== "streaming"),
        homeMedia: { ...prefs?.homeMedia, streaming: { ...prefs?.homeMedia?.streaming, shown: true } },
      }).catch(() => toast(t("Stremio connection unavailable"), "warn", "stremio"));
      setFocus("next");
    },
  });
  useEffect(() => {
    if (present && linked) nextButton.current?.focus({ preventScroll: true });
  }, [linked, present]);
  const link = ticket?.link;
  const qr = useMemo(() => {
    if (!link) return null;
    const code = qrcode(0, "M");
    code.addData(link);
    code.make();
    return code.createDataURL(5, 20);
  }, [link]);
  const connect = () => {
    if (ticket) {
      void open(ticket.link).then((opened) => {
        if (!opened) return;
        setDismissHover(true);
        setFocus("next");
        nextButton.current?.focus({ preventScroll: true });
      });
    } else if (isTauri) void begin();
    else void api.openUrl(STREMIO_WEB);
  };
  const showConnect = !linked && !checking && (!busy || !!ticket);
  const current = showConnect ? focus : "next";
  const moveFocus = (target: typeof focus) => {
    setFocus(target);
    if (document.activeElement === connectButton.current || document.activeElement === nextButton.current) {
      (target === "next" ? nextButton : connectButton).current?.focus({ preventScroll: true });
    }
  };
  useInput((action) => {
    if (action === "b") return onBack();
    if (action === "y") return onNext();
    if (action === "a") return current === "next" ? onNext() : connect();
    if (action === "up" || action === "left") return showConnect && current === "next" ? moveFocus("connect") : "edge";
    if (action === "down" || action === "right") return current === "connect" ? moveFocus("next") : "edge";
    return "silent";
  }, Layer.setup + 1, present);
  useHints([["a", "Select"], ["b", "Back"], ["y", "Skip", true]], Layer.setup + 1, present);

  const codePending = busy && !ticket;
  const label = link || codePending ? t("Or sign in on the website") : t(isTauri ? "Request a new code" : "Open Stremio");
  return <section className="setup-extra setup-extra-streaming" aria-label="Stremio" inert={!present}>
    <div className="setup-extra-heading">
      <span className="setup-streaming-illustration" aria-hidden="true"><AsterIcon name="stremio" /></span>
      <h1>Stremio</h1>
      <p>{t("Sign in to Stremio to watch your films and TV shows right in Aster.")}</p>
    </div>
    {linked ? <p className="setup-extra-saved" role="status"><span aria-hidden="true">✓</span>{t("Sign-in complete")}</p>
      : <div className="setup-streaming-pair">
        {(qr || codePending) && <div className="setup-streaming-qr-slot">
          {qr ? <img src={qr} className="setup-streaming-qr" alt={t("Scan to sign in to Stremio")} />
            : <span className="setup-extra-status" role="status" aria-label={t("Loading…")}><AsterLoader decorative delay={200} size="2.2rem" /></span>}
        </div>}
        {(ticket || codePending) && <strong aria-hidden={!ticket || undefined} aria-label={ticket ? t("Sign-in code") + " " + ticket.code : undefined}>
          {ticket?.code ?? "\u00a0"}
        </strong>}
        {checking && !codePending && <p className="setup-extra-status" role="status" aria-label={t("Loading…")}><AsterLoader decorative delay={200} /></p>}
        {(showConnect || codePending) && <SetupAction ref={connectButton}
          className={`setup-streaming-website${dismissHover ? " has-opened-site" : ""}${codePending ? " is-reserved" : ""}`}
          disabled={codePending} aria-hidden={codePending || undefined} focused={current === "connect"}
          onFocus={() => setFocus("connect")} onPointerLeave={() => setDismissHover(false)} onClick={connect}>{label}</SetupAction>}
      </div>}
    {waitingOnSite && !message && <p className="setup-extra-status" role="status">{t("Confirm the displayed code on the website.")}</p>}
    {message && message !== "Request a new code" && <p className="setup-extra-status is-error" role="status">{t(message)}</p>}
    <div className="setup-extra-actions">
      <SetupAction ref={nextButton} focused={current === "next"} onFocus={() => setFocus("next")} onClick={onNext}>{t("Continue")}</SetupAction>
    </div>
  </section>;
}
