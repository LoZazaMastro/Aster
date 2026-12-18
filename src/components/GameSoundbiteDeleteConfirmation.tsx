import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { deleteDownloadedSoundbites } from "../gameMedia";
import { errorText, t } from "../i18n";
import { toast } from "../store";
import { AccountCard } from "./AccountCard";

/** Yes/No confirmation for Settings → Game themes → "Delete all downloaded soundbites". */
export function GameSoundbiteDeleteConfirmation({ onClose }: { onClose: () => void }) {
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
      const result = await deleteDownloadedSoundbites();
      if (result.failedFiles > 0) {
        setError(t("Some downloaded soundbites could not be deleted"));
        return;
      }
      const message = result.removedFiles > 0 ? t("{n} downloaded soundbites deleted", { n: result.removedFiles })
        : t(result.soundbites.length > 0 ? "Downloaded soundbites removed" : "No downloaded soundbites to delete");
      toast(message, result.removedFiles || result.soundbites.length ? "good" : undefined);
      finish();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      pending.current = false;
      setWorking(false);
    }
  }

  const host = document.querySelector(".app") ?? document.body;
  return createPortal(<AccountCard role="alertdialog" title={t("Delete all downloaded soundbites?")}
    intro={t("Launch soundbites downloaded from iiDB are deleted. Game themes and imported soundbites are kept.")}
    status={working ? t("Deleting downloaded soundbites…") : undefined} feedback={error}
    busy={working} onClose={close} backLabel="No" actions={[
      { id: "no", icon: "back", label: t("No"), run: close },
      { id: "yes", icon: "trash", label: t("Yes"), pending: working, run: () => void remove() },
    ]} />, host);
}
