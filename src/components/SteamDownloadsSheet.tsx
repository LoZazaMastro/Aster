import { useEffect, useMemo, useRef, useState } from "react";
import qrcode from "qrcode-generator";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { toast } from "../store";
import { onSteamDownloadsQr, steamDownloadsCancelSignIn, steamDownloadsSignIn, type SteamDownloadsStatus } from "../steamDownloads";
import { AccountCard } from "./AccountCard";
import { AsterLoader } from "./AsterLoader";
import { QrFailed } from "./SteamSignIn";
import "./steam-sign-in.css";

/**
 * The second Steam sign-in, for installs without the Steam window: a QR code for the Steam
 * app on the phone, so it works from the sofa with only a controller.
 */
export function SteamDownloadsSheet({ onDone, onClose }: { onDone: (status: SteamDownloadsStatus) => void; onClose: () => void }) {
  const [url, setUrl] = useState<string | null>(null);
  const [scanned, setScanned] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const finished = useRef(false);

  useEffect(() => {
    let live = true;
    setUrl(null);
    setScanned(false);
    setError(null);
    const events = onSteamDownloadsQr((event) => {
      if (event.step === "code") { setUrl(event.url); setScanned(false); }
      else setScanned(true);
    });
    void events.ready.then(() => live ? steamDownloadsSignIn() : Promise.reject(null)).then((status) => {
      if (!live) return;
      finished.current = true;
      toast(t("Installs without the Steam window are on"), "good");
      onDone(status);
    }, (reason) => {
      if (live && reason !== null) setError(errorText(reason));
    });
    return () => {
      live = false;
      events.stop();
      if (!finished.current) void steamDownloadsCancelSignIn();
    };
  }, [attempt]); // eslint-disable-line react-hooks/exhaustive-deps

  const qr = useMemo(() => {
    if (!url) return null;
    const code = qrcode(0, "M");
    code.addData(url);
    code.make();
    return code.createDataURL(6, 16);
  }, [url]);

  // Without a code there is nothing to scan: the reason takes the first line and the second keeps
  // only its room, so the sheet stays as tall as it was.
  const instructions = <>
    <p className={"keyflow-intro" + (error ? " steam-sign-in-error" : "")} role={error ? "alert" : undefined}>
      {error ?? (scanned ? t("Approve the sign-in on your phone") : t("Scan the code with the Steam app on your phone, then approve."))}</p>
    <p className="keyflow-intro" style={{ visibility: error ? "hidden" : undefined }}>{t("On the phone the request shows as «Aster». The download is done by Aurelia, the open-source Steam downloader built into Aster.")}</p>
  </>;

  return <AccountCard service="Steam" title={t("Install Steam games without the Steam window")}
    intro={t("This is a second sign-in to Steam, used only to download games. Aster then installs them into your Steam library without opening the Steam window. Updates and playing stay with Steam, and the Steam sign-in on this PC isn't touched.")}
    instructions={instructions} inputPriority={Layer.modal + 1} onClose={onClose} selectAction={error ? "retry" : undefined}
    actions={error ? [{ id: "retry", icon: "sync", label: t("Retry"), run: () => setAttempt((n) => n + 1) }, { id: "back", icon: "back", label: t("Cancel"), run: onClose }]
      : [{ id: "back", icon: "back", label: t("Cancel"), run: onClose }]}>
    <div style={{ display: "grid", placeItems: "center", minHeight: 240, margin: "8px 0" }} aria-live="polite">
      {error ? <QrFailed /> : scanned ? <AsterLoader decorative />
        : qr ? <img src={qr} alt="" width={232} height={232} style={{ borderRadius: 12, imageRendering: "pixelated" }} />
        : <span className="keyflow-intro"><AsterLoader decorative className="is-trailing" /> {t("Preparing the code…")}</span>}
    </div>
  </AccountCard>;
}
