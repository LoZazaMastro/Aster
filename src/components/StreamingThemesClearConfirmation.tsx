import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { clearStreamingThemes } from "../gameMedia";
import { errorText, t } from "../i18n";
import { toast } from "../store";
import { AccountCard } from "./AccountCard";

/** Yes/No confirmation for Settings → Game themes → "Remove current associations". */
export function StreamingThemesClearConfirmation({ onClose }: { onClose: () => void }) {
  const [working, setWorking] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef(false);
  // Settings owns the fade: closing the flow cross-fades the card away over a still page.
  const finish = onClose;
  const close = () => { if (!pending.current) finish(); };

  async function remove() {
    if (pending.current) return;
    pending.current = true;
    setWorking(true);
    setError("");
    try {
      const removed = await clearStreamingThemes();
      toast(removed === 1 ? t("1 theme association removed") : removed ? t("{n} theme associations removed", { n: removed }) : t("No theme associations to remove"), removed ? "good" : undefined);
      finish();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      pending.current = false;
      setWorking(false);
    }
  }

  const host = document.querySelector(".app") ?? document.body;
  return createPortal(<AccountCard role="alertdialog" title={t("Remove current associations?")}
    intro={t("Themes that play from YouTube without being downloaded are removed from your games. Downloaded themes and your own audio files are kept.")}
    status={working ? t("Removing associations…") : undefined} feedback={error}
    busy={working} onClose={close} backLabel="No" actions={[
      { id: "no", icon: "back", label: t("No"), run: close },
      { id: "yes", icon: "trash", label: t("Yes"), pending: working, run: () => void remove() },
    ]} />, host);
}
