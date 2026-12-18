import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { CinemaDownload } from "../cinemaState";
import { t } from "../i18n";
import { cinemaText as c } from "../locales/cinema";
import { toast } from "../store";
import { AccountCard, type AccountAction } from "./AccountCard";

type Action = "pause" | "resume" | "delete";

export function CinemaDownloadActions({ job, onAction, onClose, confirmDelete = false }: {
  job: CinemaDownload;
  confirmDelete?: boolean;
  onAction: (action: Action) => Promise<void>;
  onClose: () => void;
}) {
  const [confirm, setConfirm] = useState(confirmDelete);
  const [working, setWorking] = useState<Action>();
  const [error, setError] = useState("");
  const pending = useRef(false);
  const close = () => {
    if (pending.current) return;
    if (confirm && !confirmDelete) { setConfirm(false); setError(""); }
    else onClose();
  };

  const run = async (action: Action) => {
    if (pending.current) return;
    pending.current = true;
    setWorking(action);
    setError("");
    try {
      await onAction(action);
      if (action === "delete") toast(c("Download deleted"), "good", "stremio");
      onClose();
    } catch (reason) {
      setError(c(action !== "delete" ? "Download error" : String(reason) === "cinema-delete-unverified"
        ? "Aster could not verify the download file."
        : "Could not delete the download. Close any app using this file and try again."));
    } finally {
      pending.current = false;
      setWorking(undefined);
    }
  };

  const resume = job.status === "paused" || job.status === "error";
  const toggle: Action = resume ? "resume" : "pause";
  const actions: AccountAction[] = confirm ? [
    { id: "cancel", icon: "cancel", label: t("Cancel"), run: close },
    { id: "delete", icon: "trash", label: c("Delete download"), pending: working === "delete", run: () => void run("delete") },
  ] : [
    ...(job.status === "complete" ? [] : [{ id: toggle, icon: resume ? "play" as const : "pause" as const,
      label: t(resume ? "Resume" : "Pause"), pending: working === toggle, run: () => void run(toggle) }]),
    { id: "delete", icon: "trash", label: c("Delete download"), run: () => { setConfirm(true); setError(""); } },
  ];

  const host = document.querySelector(".app") ?? document.body;
  return createPortal(<AccountCard key={confirm ? "confirm" : "actions"} compact role={confirm ? "alertdialog" : "dialog"}
    service={confirm ? job.title : undefined} title={confirm ? c("Delete download") : job.title}
    intro={confirm ? c("Delete this download and its file from this PC?") : undefined}
    status={working === "delete" ? c("Deleting download…") : undefined} feedback={error}
    actions={actions} busy={!!working} onClose={close} backLabel={confirm ? "Cancel" : "Back"} />, host);
}
