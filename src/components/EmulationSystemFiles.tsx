import type { ReactNode, RefObject } from "react";
import { useIsPresent } from "motion/react";
import type { BiosFolderEmulator, BiosFolderReport } from "../emulator";
import { t } from "../i18n";
import { AsterLoader } from "./AsterLoader";
import { FolderIcon } from "./FolderPicker";
import { PanelList, type PanelRow } from "./PanelList";
import { SettingsContext } from "./SettingsContext";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { SetupScroll } from "./SetupScroll";

const filingInstructions = () => t("Put the files listed below in this folder. Drop in individual files, folders or archives like ZIP, 7z or RAR. Aster will put them where each emulator needs them.");

function fileStatus(row: BiosFolderEmulator, file: string) {
  const name = t(file);
  switch (row.downloads?.[file]) {
    case "failed": return t("Aster will retry the download of {file}", { file: name });
    case "downloading": return t("Downloading {file}", { file: name });
    case "waiting": return t("Downloaded {file}. Waiting for the emulator to use it.", { file: name });
    default: return name;
  }
}

export function EmulationSystemFiles({ report, issue, actions, viewportRef }: {
  report: BiosFolderReport | undefined;
  issue?: string;
  actions: ReactNode;
  viewportRef?: RefObject<HTMLDivElement | null>;
}) {
  const missing = (report?.emulators ?? []).filter((row) => row.missing.length > 0);
  const manual = missing.some((row) => row.missing.some((name) => !row.downloads?.[name]));
  const title = issue ? t("System files for your emulators")
    : missing.length ? t("System files still missing") : t("System files are ready");
  return <section className="setup-system-files">
    <div className="setup-system-files-copy">
    <header className="setup-head">
      <h1 className="setup-title">{title}</h1>
      {manual && <p>{filingInstructions()}</p>}
      {report?.folder && <p className="setup-system-files-path"><FolderIcon /><code>{report.folder}</code></p>}
    </header>
    {issue && <p className="setup-emulation-issue" role="status">{issue}</p>}
    {missing.length > 0 && <SetupScroll viewportRef={viewportRef} frameClassName="setup-system-files-scroll" label={title}>
      <ul className="setup-system-files-list">
        {missing.map((row) => {
          const names = row.missing.filter((file) => !row.downloads?.[file]).map((file) => t(file));
          return <li className="aster-row setup-system-files-row" key={row.profileId}>
            <strong>{row.name}</strong>
            {names.length > 0 && <span>{names.join(" · ")}</span>}
            {row.missing.some((file) => row.downloads?.[file]) && <span role="status">
              {row.missing.filter((file) => row.downloads?.[file]).map((file) => fileStatus(row, file)).join(" · ")}
            </span>}
            {row.pendingEmulator && <span>{t("The emulator is installing it")}</span>}
          </li>;
        })}
      </ul>
    </SetupScroll>}
    {manual && <p className="setup-note">{t("Aster does not help you find these files.")}</p>}
    <div className="setup-system-files-actions">{actions}</div>
    </div>
    <div className="setup-system-files-icon" aria-hidden="true">
      <SettingsShortcutIcon id="emulation-library-setup" />
    </div>
  </section>;
}

export function SettingsSystemFiles({ title, report, issue, checking, active, onOpenFolder, onRetry, onContinue, onBack }: {
  title: string;
  report: BiosFolderReport | undefined;
  issue?: string;
  checking: boolean;
  active: boolean;
  onOpenFolder: () => void;
  onRetry: () => void;
  onContinue: () => void;
  onBack: () => void;
}) {
  const present = useIsPresent();
  const missing = (report?.emulators ?? []).filter((row) => row.missing.length > 0);
  const manual = missing.some((row) => row.missing.some((name) => !row.downloads?.[name]));
  const rows: PanelRow[] = checking ? [] : [
    ...(report?.folder ? [{ id: "open-bios", label: t("Open the BIOS folder"), detail: report.folder,
      leading: <SettingsShortcutIcon id="emulation-library-setup" />, run: onOpenFolder }] : []),
    ...missing.map((row) => ({
      id: "missing:" + row.profileId,
      label: row.name,
      detail: row.missing.map((file) => fileStatus(row, file)).join(" · "),
      readOnly: true,
    })),
    ...(issue ? [{ id: "retry-bios", label: t("Check BIOS and firmware again"), run: onRetry }] : []),
    { id: "continue", label: t("Continue"), run: onContinue },
  ];
  return <PanelList title={title} rows={rows} initialId={report?.folder ? "open-bios" : "retry-bios"}
    active={active && present} onClose={onBack} onSkip={onContinue} syncFocus themedScroll entryAnimation={false}
    context={() => <SettingsContext item={{ id: "emu-bios", label: t("BIOS and firmware") }} />}>
    {checking ? <AsterLoader label={t("Preparing BIOS and firmware")} /> : <>
      {issue && <p className="emulator-status is-error" role="status">{issue}</p>}
      {manual && <p className="emulator-status"><strong>{t("System files still missing")}</strong>{" "}{filingInstructions()}</p>}
      {manual && <p className="setup-note">{t("Aster does not help you find these files.")}</p>}
    </>}
  </PanelList>;
}
