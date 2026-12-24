import { useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import qrcode from "qrcode-generator";
import { errorText, t } from "../i18n";
import { ease, screenEntryDuration } from "../motion";
import { usePanelEntry } from "../panelMotion";
import { sound } from "../sound";
import { rescan } from "../store";
import { forgetSteamDownloadsStatus, onSteamDownloadsQr, steamDownloadsCancelSignIn, steamQrSignIn } from "../steamDownloads";
import type { AccountsStatus } from "../types";
import { AccountCard, type AccountAction } from "./AccountCard";
import { AsterLoader } from "./AsterLoader";
import "./music-account.css";
import "./steam-sign-in.css";

type Phase = "preparing" | "code" | "scanned" | "approved" | "web" | "done" | "error";

/** Stands where the code would be when Steam gives none. Tabler «qrcode-off». */
export function QrFailed() {
  return <svg className="steam-sign-in-failed" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5"
    strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="M8 4h1a1 1 0 0 1 1 1v1m-.297 3.711a1 1 0 0 1 -.703 .289h-4a1 1 0 0 1 -1 -1v-4c0 -.275 .11 -.524 .29 -.705M7 17v.01M14 5a1 1 0 0 1 1 -1h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1l0 -4M7 7v.01M4 15a1 1 0 0 1 1 -1h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1l0 -4M17 7v.01M20 14v.01M14 14v3M14 20h3M3 3l18 18" />
  </svg>;
}

/** How long the check mark stays before the sheet closes by itself. */
const DONE_PAUSE = 1400;

/**
 * Aster's Steam sign-in, in Settings and in setup alike: a QR code for the Steam app on the
 * phone, so it works with only a controller, ending on a check mark. One approval gives Aster
 * the library reads and the installs without the Steam window. Steam's own sign-in page stays
 * as «Sign in another way», for people without the Steam app.
 */
export function SteamSignIn({ signInAnotherWay, onChange, onClose, intro, cancelLabel }: {
  signInAnotherWay: () => Promise<AccountsStatus>;
  /** Replaces the usual explanation, for the one-time offer after an update (SteamQrOffer.tsx). */
  intro?: string;
  cancelLabel?: string;
  onChange: (status: AccountsStatus) => void;
  onClose: () => void;
}) {
  const [phase, setPhase] = useState<Phase>("preparing");
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const finished = useRef(false);
  const animate = usePanelEntry();
  const close = useRef(onClose);
  close.current = onClose;

  const succeed = (next: AccountsStatus) => {
    finished.current = true;
    forgetSteamDownloadsStatus();
    onChange(next);
    if (!next.steam.connected) {
      finished.current = false;
      setError(t("Not signed in"));
      setPhase("error");
      return;
    }
    setPhase("done");
    sound.success();
    rescan(true);
  };

  useEffect(() => {
    if (phase !== "done") return;
    const timer = window.setTimeout(() => close.current(), DONE_PAUSE);
    return () => window.clearTimeout(timer);
  }, [phase]);

  useEffect(() => {
    if (attempt < 0) return;
    let live = true;
    setUrl(null);
    setPhase("preparing");
    const events = onSteamDownloadsQr((event) => {
      if (!live) return;
      if (event.step === "code") { setUrl(event.url); setPhase("code"); }
      else setPhase(event.step);
    });
    void events.ready.then(() => live ? steamQrSignIn() : Promise.reject(null)).then((next) => {
      if (live) succeed(next);
    }, (reason) => {
      if (!live || reason === null) return;
      setError(errorText(reason));
      setPhase("error");
    });
    return () => {
      live = false;
      events.stop();
      if (!finished.current) void steamDownloadsCancelSignIn();
    };
  }, [attempt]); // eslint-disable-line react-hooks/exhaustive-deps

  const anotherWay = async () => {
    // Stops the QR sign-in, then opens Steam's own page above Aster.
    setAttempt(-1);
    setError(null);
    setPhase("web");
    try {
      succeed(await signInAnotherWay());
    } catch (reason) {
      setError(errorText(reason));
      setPhase("error");
    }
  };
  const retry = () => {
    setError(null);
    setAttempt((n) => Math.max(0, n) + 1);
  };

  const qr = useMemo(() => {
    if (!url) return null;
    const code = qrcode(0, "M");
    code.addData(url);
    code.make();
    return code.createDataURL(6, 16);
  }, [url]);

  const busy = phase === "approved" || phase === "web" || phase === "done";
  const line: Record<Phase, string> = {
    preparing: t("Preparing the code…"),
    code: t("Open the Steam app on your phone, go to Steam Guard and scan this code. The request shows as «Aster»."),
    scanned: t("Approve the sign-in on your phone"),
    approved: t("Approved. Aster is opening your Steam library…"),
    web: t("Finish signing in in the {service} window…", { service: "Steam" }),
    done: t("Aster now shows every game you own and your playtime."),
    // The reason takes the line under the box, so the sheet keeps its height.
    error: error ?? "",
  };
  const shown = phase === "code" && qr ? "code" : phase === "done" ? "done" : phase === "error" ? "error" : "wait";
  const fade = { duration: animate ? screenEntryDuration : 0, ease };
  const actions: AccountAction[] = [
    ...(phase === "error" ? [{ id: "retry", icon: "sync" as const, label: t("Retry"), run: retry }] : []),
    { id: "web", icon: "signin", label: t("Sign in another way"), run: () => void anotherWay(), pending: phase === "web" },
    { id: "back", icon: "back", label: cancelLabel ?? t("Cancel"), run: onClose },
  ];

  return <AccountCard service="Steam" className={`steam-sign-in${phase === "done" ? " is-done" : ""}`}
    title={phase === "done" ? t("You're signed in to Steam") : t("Sign in to {service}", { service: "Steam" })}
    intro={intro ?? t("Scan a code with the Steam app on your phone and approve: Aster never sees your password. This one sign-in brings in every game you own with your playtime, and lets Aster install games into your Steam library without opening the Steam window.")}
    busy={busy} onClose={onClose} actions={actions} initialAction="back" selectAction={phase === "error" ? "retry" : undefined}>
    <div className="steam-sign-in-code" aria-live="polite">
      <AnimatePresence initial={false}>
        <motion.div key={shown} className="steam-sign-in-face" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
          {shown === "code" && qr ? <img src={qr} alt="" width={232} height={232} className="steam-sign-in-qr" />
            : shown === "done" ? <span className="music-connection-check is-animated steam-sign-in-check" aria-hidden="true">
              {/* Tabler «check». */}
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                <path pathLength="1" d="M5 12l5 5l10 -10" />
              </svg>
            </span>
            : shown === "wait" ? <AsterLoader decorative variant="block" /> : <QrFailed />}
        </motion.div>
      </AnimatePresence>
    </div>
    <p className={"keyflow-intro steam-sign-in-line" + (phase === "error" ? " steam-sign-in-error" : "")} role={phase === "error" ? "alert" : "status"}>{line[phase]}</p>
    <p className="keyflow-intro steam-sign-in-note" style={{ visibility: phase === "done" ? "hidden" : undefined }}>
      {t("No Steam app on your phone? «Sign in another way» opens Steam's own sign-in page above Aster.")}
    </p>
  </AccountCard>;
}
