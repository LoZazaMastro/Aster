import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { deleteDownloadedGameThemes } from "../gameMedia";
import { errorText, t } from "../i18n";
import { toast } from "../store";
import type { Game } from "../types";
import { AccountCard } from "./AccountCard";

export function GameThemeDownloadConfirmation({ game, onClose }: { game?: Game; onClose: () => void }) {
  const [working, setWorking] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef(false);
  const close = () => { if (!pending.current) onClose(); };

  async function remove() {
    if (pending.current) return;
    pending.current = true;
    setWorking(true);
    setError("");
    try {
      const result = await deleteDownloadedGameThemes(game?.id);
      if (result.failedFiles > 0) {
        setError(t("Some downloaded tracks could not be deleted"));
        return;
      }
      const message = result.removedFiles > 0 ? t("{n} downloaded tracks deleted", { n: result.removedFiles })
        : t(result.themes.length > 0 ? "Downloaded themes removed" : "No downloaded tracks to delete");
      toast(message, result.removedFiles || result.themes.length ? "good" : undefined);
      onClose();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      pending.current = false;
      setWorking(false);
    }
  }

  const intro = t(game
      ? "Delete this game’s downloaded tracks and keep its local or streaming theme."
      : "Delete theme tracks downloaded by Aster. Soundbites, local audio and streaming themes are kept.");
  const host = document.querySelector(".app") ?? document.body;
  return createPortal(<AccountCard role="alertdialog" service={game?.name}
    title={t(game ? "Delete downloaded tracks for this game" : "Delete all downloaded game themes")}
    intro={intro} status={working ? t("Deleting downloaded tracks…") : undefined} feedback={error}
    busy={working} onClose={close} backLabel="Cancel" actions={[
      { id: "cancel", icon: "cancel", label: t("Cancel"), run: close },
      { id: "delete", icon: "trash", label: t("Delete downloaded tracks"), pending: working, run: () => void remove() },
    ]} />, host);
}

