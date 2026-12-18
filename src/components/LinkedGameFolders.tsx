import { PanelRowAction } from "./PanelList";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import { isTauri } from "../api";
import { listLinkedGameFolders, setLinkedGameFolderExclusion, syncLinkedGameFolders,
  unlinkGameFolder, type LinkedGameFolder, type LinkedGameFolderExclusion } from "../asterApi";
import { errorText, t } from "../i18n";
import { folderScanWarning } from "../folderScanStatus";
import { toast } from "../store";
import { FolderPicker } from "./FolderPicker";
import { PanelList, type PanelRow } from "../ui";

const basename = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;

export function useLinkedFolders(active: boolean) {
  const [folders, setFolders] = useState<LinkedGameFolder[]>();
  const [failed, setFailed] = useState(false);
  const revision = useRef(0);
  const refresh = useCallback(() => {
    const request = ++revision.current;
    void listLinkedGameFolders().then((result) => {
      if (request !== revision.current) return;
      setFolders(result);
      setFailed(false);
    }, () => { if (request === revision.current) setFailed(true); });
  }, []);
  useEffect(() => {
    if (!active) return;
    const listener = isTauri ? listen("linked-game-folders-updated", refresh) : undefined;
    refresh();
    return () => {
      revision.current++;
      void listener?.then((dispose) => dispose()).catch(() => {});
    };
  }, [active, refresh]);
  const replace = (result: LinkedGameFolder[]) => {
    revision.current++;
    setFolders(result);
    setFailed(false);
  };
  return { folders, failed, refresh, replace };
}

export function LinkedGameFolders({ folder, replace, onClose }: {
  folder?: LinkedGameFolder; replace: (folders: LinkedGameFolder[]) => void; onClose: () => void;
}) {
  const [showExclusions, setShowExclusions] = useState(false);
  const [restoreExclusionsFocus, setRestoreExclusionsFocus] = useState(false);
  const [picker, setPicker] = useState<LinkedGameFolderExclusion["kind"]>();
  const [pending, setPending] = useState(false);
  const exclusionLabel = t("Files and subfolders excluded from scanning");
  async function update(operation: () => Promise<LinkedGameFolder[]>, after?: () => void) {
    if (pending) return;
    setPending(true);
    try { replace(await operation()); after?.(); }
    catch (error) { toast(errorText(error), "warn"); }
    finally { setPending(false); }
  }
  const folderRows: PanelRow[] = !folder ? [] : showExclusions ? [
    { id: "exclude-folder", label: t("Ignore a folder"), run: () => setPicker("directory") },
    { id: "exclude-file", label: t("Ignore a file"), run: () => setPicker("file") },
    ...folder.exclusions.map((entry) => ({
      id: entry.path, label: basename(entry.path), detail: entry.path, value: <PanelRowAction label={t("Include again")} />,
      run: () => void update(() => setLinkedGameFolderExclusion(folder.id, entry.path, entry.kind, false)),
    })),
  ] : [
    { id: "sync-folder", label: t("Sync now"), run: () => void update(() => syncLinkedGameFolders(folder.id)) },
    { id: "exclusions", label: exclusionLabel, value: String(folder.exclusions.length), run: () => setShowExclusions(true) },
    { id: "unlink-folder", label: t("Unlink folder"), run: () => void update(() => unlinkGameFolder(folder.id), onClose) },
  ];
  const back = () => {
    if (!showExclusions) return onClose();
    setRestoreExclusionsFocus(true);
    setShowExclusions(false);
  };
  return <>
    <PanelList key={String(showExclusions)} syncFocus title={showExclusions ? exclusionLabel : folder ? basename(folder.path) : t("Synced folders")}
      context={item => <SettingsContext item={{ id: "linked-folder-" + (folder?.exclusions.some(entry => entry.path === item.id) ? "include" : item.id), label: item.label }} />}
      rows={folderRows.map((row) => ({ ...row, disabled: pending }))}
      initialId={!showExclusions && restoreExclusionsFocus ? "exclusions" : undefined}
      active={!picker} themedScroll onClose={back}>
      <div className="aster-panel-heading" aria-live="polite">
        {folder && <p className="aster-linked-folder-path">{folder.path}</p>}
        {pending && <p>{t("Scanning…")}</p>}
        {!pending && !showExclusions && folder?.status === "partial" && folder.scanIssue !== "unreadableEntries" && <p>{folderScanWarning(folder.scanIssue)}</p>}
      </div>
    </PanelList>
    {picker && folder && <FolderPicker initial={folder.path} cancelDirect mode={picker === "file" ? "file" : "folder"}
      title={t(picker === "file" ? "Choose a file to ignore" : "Choose a folder to ignore")}
      onDone={(path) => {
        setPicker(undefined);
        if (path) void update(() => setLinkedGameFolderExclusion(folder.id, path, picker, true));
      }} />}
  </>;
}
import { SettingsContext } from "./SettingsContext";
