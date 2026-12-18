import { PanelRowAction } from "./PanelList";
import { AnimatePresence } from "motion/react";
import { useRef, useState } from "react";
import { patchAster } from "../aster";
import { emulationPathKey as pathKey, uniqueEmulationRoots } from "../emulationCatalog";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { useStore } from "../store";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterIcon } from "./AsterIcon";
import { DEFAULT_EMULATION_GRAPHICS } from "./EmulationGraphicsControls";
import { FolderPicker } from "./FolderPicker";
import { SettingsPopup } from "./SettingsPopup";

export function EmulationFoldersSettings({ onClose, onSearch }: { onClose: () => void; onSearch: (folder: string) => void }) {
  const prefs = useStore((state) => state.settings?.aster);
  const [picking, setPicking] = useState(false);
  // A folder just added holds games Aster hasn't looked at yet: the next step is offered here,
  // so adding a folder doesn't end with nothing happening.
  const [added, setAdded] = useState<string>();
  const [removing, setRemoving] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [issue, setIssue] = useState("");
  const writing = useRef(false);
  const folders = uniqueEmulationRoots([
    ...(prefs?.emulation?.roots ?? []), prefs?.emulationRoot ?? "",
    ...(prefs?.emulatorProfiles ?? []).map((profile) => profile.folder ?? ""),
  ]);
  async function save(folder: string, remove: boolean) {
    if (writing.current) return;
    writing.current = true;
    setBusy(true);
    setIssue("");
    try {
      const current = useStore.getState().settings?.aster;
      const emulation = { ...DEFAULT_EMULATION_GRAPHICS, ...current?.emulation };
      const matches = (value?: string) => !!value && pathKey(value) === pathKey(folder);
      if (remove) {
        await patchAster({
          emulation: { ...emulation, roots: (emulation.roots ?? []).filter((root) => !matches(root)),
            reviewedRoots: emulation.reviewedRoots?.filter((root) => !matches(root)) },
          emulationRoot: matches(current?.emulationRoot) ? "" : current?.emulationRoot,
          emulatorProfiles: current?.emulatorProfiles?.map((profile) => matches(profile.folder) || matches(profile.discoveredFolder)
            ? { ...profile, folder: matches(profile.folder) ? undefined : profile.folder,
              discoveredFolder: matches(profile.discoveredFolder) ? undefined : profile.discoveredFolder } : profile),
        });
      } else {
        await patchAster({ emulation: { ...emulation, roots: uniqueEmulationRoots([...(emulation.roots ?? []), folder]) } });
        setAdded(folder);
      }
    } catch (error) {
      setIssue(errorText(error));
    } finally {
      writing.current = false;
      setBusy(false);
    }
  }
  return <>
    {/* Andrea, 10 Dec (E79): a pop-up like «Manage installed games», not a page. */}
    <SettingsPopup label={t("Emulation game folders")} heading={t("Emulation game folders")} active={!picking && !removing && !busy && !added}
      initialId="emulation-folder-add" onClose={onClose}
      rows={[
        ...folders.map((folder) => ({ id: folder, label: folder, leading: <AsterIcon name="collection" />,
          value: <PanelRowAction label={t("Remove")} />, disabled: busy, run: () => setRemoving(folder) })),
        { id: "emulation-folder-add", label: t("Add a folder"), leading: <AsterIcon name="collection" />,
          disabled: busy, run: () => setPicking(true) },
      ]}>
      {issue && <p className="emulator-status is-error" role="alert">{issue}</p>}
    </SettingsPopup>
    {picking && <FolderPicker cancelDirect title={t("Choose a ROM folder")} initial={folders[0] ?? null}
      onDone={(folder) => { setPicking(false); if (folder) void save(folder, false); }} />}
    <AnimatePresence>{removing && <ActionConfirmation key="remove"
      title={t("Remove this game folder?")} description={t("Aster stops scanning this folder. Your files stay on your PC.")}
      confirmLabel={t("Remove")} icon="trash" priority={Layer.modal + 1} showCancel
      close={() => setRemoving(undefined)} confirm={() => { setRemoving(undefined); void save(removing, true); }} />}
      {added && !removing && <ActionConfirmation key="search"
        title={t("Look for games in this folder now?")} description={t("Aster opens the emulation library setup to find the games and add them.")}
        confirmLabel={t("Search now")} priority={Layer.modal + 1} showCancel initialAction="confirm"
        close={() => setAdded(undefined)} confirm={() => { setAdded(undefined); onSearch(added); }} />}</AnimatePresence>
  </>;
}
