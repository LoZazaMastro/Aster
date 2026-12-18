import { CancelIcon } from "./ShortcutGlyph";
import { formatCalendarDate } from "../clock";
import { useEffect, useState } from "react";
import { createAsterBackup, findAsterBackup, inspectAsterBackup, restoreAsterBackup, type BackupInfo } from "../asterBackup";
import { errorText, locale, t } from "../i18n";
import { Layer } from "../input";
import { restoreSavedPreferences, toast } from "../store";
import { FolderPicker } from "./FolderPicker";
import { PanelList, type PanelRow } from "./PanelList";
import "./aster-backup.css";

type Props = {
  restoreOnly?: boolean;
  initialAction?: "create" | "restore";
  initialBackup?: BackupInfo | null;
  onClose: () => void;
  onRestore?: (info: BackupInfo) => void;
};

function infoText(info: BackupInfo) {
  const date = new Date(info.timestamp);
  const timestamp = Number.isFinite(date.getTime()) ? formatCalendarDate(new Intl.DateTimeFormat(locale(), { dateStyle: "medium", timeStyle: "short" }), date) : "";
  return t("{date} · {artworkCount} artwork sets · {curtainCount} Launch Curtains · {assetCount} media files", { ...info, date: timestamp });
}

export function AsterBackupPanel({ restoreOnly = false, initialAction, initialBackup, onClose, onRestore }: Props) {
  const [discovered, setDiscovered] = useState(initialBackup ?? null);
  const [selected, setSelected] = useState<BackupInfo | null>(null);
  const [picker, setPicker] = useState<"create" | "restore" | null>(initialAction ?? null);
  const [pending, setPending] = useState<string | null>(null);
  const [message, setMessage] = useState("");
  const priority = Layer.modal + 2;

  useEffect(() => {
    if (initialAction || initialBackup !== undefined) return;
    let active = true;
    void findAsterBackup().then((found) => { if (active) setDiscovered(found); }).catch(() => {});
    return () => { active = false; };
  }, [initialAction, initialBackup]);

  const run = (key: string, task: () => Promise<void>) => {
    if (pending) return;
    setMessage("");
    setPending(t(key));
    void task().catch((error) => setMessage(errorText(error))).finally(() => setPending(null));
  };

  const check = (path: string) => run("Reading backup…", async () => {
    setSelected(await inspectAsterBackup(path));
  });

  const choose = (path: string | null) => {
    const mode = picker;
    setPicker(null);
    if (!path) { if (initialAction) onClose(); return; }
    if (mode === "restore") {
      check(path);
    } else {
      run("Creating backup…", async () => {
        const info = await createAsterBackup(path);
        setDiscovered(info);
        const saved = t("Backup saved to {path}", { path: info.path });
        if (initialAction) { toast(saved, "good"); onClose(); } else setMessage(saved);
      });
    }
  };

  const restore = (info: BackupInfo) => run("Restoring backup…", async () => {
    let result: BackupInfo | undefined;
    await restoreSavedPreferences(async () => { result = await restoreAsterBackup(info.path); });
    setSelected(null);
    if (initialAction) { toast(t("Backup restored"), "good"); onClose(); } else setMessage(t("Backup restored"));
    if (result) onRestore?.(result);
  });

  const back = () => {
    if (pending) return;
    if (initialAction) return onClose();
    if (selected) {
      setSelected(null);
      setMessage("");
    } else onClose();
  };
  const rows: PanelRow[] = selected ? [
    { id: "confirm", label: t("Restore backup"), detail: infoText(selected), run: () => restore(selected) },
    { id: "cancel", leading: <CancelIcon />, label: t("Cancel"), run: back },
  ] : initialAction ? [] : [
    ...(!restoreOnly ? [{ id: "create", label: t("Create a ZIP backup"), run: () => setPicker("create" as const) }] : []),
    ...(discovered ? [{ id: "last", label: t("Use detected backup"), detail: infoText(discovered), run: () => check(discovered.path) }] : []),
    { id: "choose", label: t("Choose a backup ZIP"), run: () => setPicker("restore") },
  ];

  return <>
    <PanelList title={t(restoreOnly ? "Restore Aster backup" : "Aster backup")} inputPriority={priority}
      active={!picker} onClose={back} themedScroll
      rows={rows.map((row) => ({ ...row, disabled: !!pending }))}>
      {selected && <p className="aster-backup-detail">{t("Restore portable preferences, artwork and Launch Curtain from this backup?")}</p>}
      <p className="aster-backup-detail" role="status">{pending || message}</p>
    </PanelList>
    {picker && <FolderPicker priority={priority + 1} cancelDirect mode={picker === "create" ? "folder" : "file"}
      fileExtension={picker === "restore" ? ".zip" : undefined}
      title={t(picker === "create" ? "Choose backup folder" : "Choose a backup ZIP")} onDone={choose} />}
  </>;
}
