import { useState } from "react";
import { patchAster } from "../aster";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { toast, useStore } from "../store";
import { AsterIcon } from "./AsterIcon";
import { FolderPicker } from "./FolderPicker";
import { PanelList, PanelRowAction } from "./PanelList";

const pathKey = (path: string) => path.replaceAll("/", "\\").toLowerCase();
const basename = (path: string) => path.split(/[\\/]/).at(-1)?.replace(/\.exe$/i, "") || path;

export function GamingStartupProcesses({ onClose, inputPriority = Layer.modal, portalHost }: {
  onClose: () => void;
  inputPriority?: number;
  portalHost?: HTMLElement;
}) {
  const paths = useStore((state) => state.settings?.aster?.gamingStartupProcesses);
  const [picking, setPicking] = useState(false);

  const save = (gamingStartupProcesses: string[]) => {
    void patchAster({ gamingStartupProcesses }).catch((error) => toast(errorText(error), "warn"));
  };
  function finishPicking(path: string | null) {
    setPicking(false);
    if (!path || !/\.exe$/i.test(path)) return;
    const current = useStore.getState().settings?.aster?.gamingStartupProcesses ?? [];
    if (current.some(value => pathKey(value) === pathKey(path))) return;
    save([...current, path]);
  }

  return <>
    <PanelList title={t("Processes to start in Gaming Mode")} themedScroll syncFocus active={!picking}
      inputPriority={inputPriority} onClose={onClose} rows={[
        { id: "add", label: t("Add executable"), leading: <AsterIcon name="apps" />, run: () => setPicking(true) },
        ...(paths ?? []).map(path => ({
          id: pathKey(path), label: basename(path), detail: path,
          value: <PanelRowAction label={t("Remove")} />, run: () => save(
            (useStore.getState().settings?.aster?.gamingStartupProcesses ?? []).filter(current => pathKey(current) !== pathKey(path)),
          ),
        })),
      ]} />
    {picking && <FolderPicker mode="executable" cancelDirect priority={inputPriority + 1} portalHost={portalHost}
      title={t("Choose a startup executable")} onDone={finishPicking} />}
  </>;
}
