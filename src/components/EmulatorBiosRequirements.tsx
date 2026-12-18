import type { EmulatorBiosStatus } from "../emulator";
import { t } from "../i18n";

export function firmwareIssueLabel(status?: EmulatorBiosStatus): string | undefined {
  const missing = status?.requirements.filter((file) => file.need === "required" && !file.found);
  if (!missing?.length) return undefined;
  return t(missing.some((file) => file.validation === "unresolved" || file.validation === "candidate")
    ? "BIOS or firmware to check"
    : "Required BIOS or firmware missing");
}

export function unboundXboxDiskFolder(status?: EmulatorBiosStatus): string | undefined {
  return status?.canImport && status.requirements.some((file) => file.label === "Xbox HDD (QCOW2)" && !file.found && file.validation === "candidate")
    ? status.folder ?? undefined : undefined;
}

export function EmulatorBiosRequirements({ status, automatic = false }: { status: EmulatorBiosStatus; automatic?: boolean }) {
  const heading = firmwareIssueLabel(status) ?? t(status.need === "required" ? "Required BIOS and firmware found"
    : status.need === "optional" ? "Optional BIOS and firmware"
    : status.need === "conditional" ? "BIOS depends on the game or core"
    : "No BIOS needed for standard use");
  return <div className="emulator-bios-status" role="status">
    <strong>{heading}</strong>
    {status.requirements.length > 0 && <ul>{status.requirements.map((file) => {
      const name = file.filenames?.join(", ") || t(file.label);
      const state = t(file.validation === "unresolved" ? "Could not be checked"
        : file.validation === "candidate" ? "Detected" : file.found ? "Found" : file.need === "optional" ? "Optional" : "Missing");
      const required = file.need === "required";
      const unverified = file.validation === "candidate" || file.validation === "unresolved";
      return <li key={file.label} className={unverified ? undefined : file.found ? "is-found" : required ? "is-missing" : undefined}
        aria-label={`${name} · ${state}`}>
        <span aria-hidden="true">{unverified ? "•" : file.found ? "✓" : "○"}</span><span>{name} · {state}</span>
      </li>;
    })}</ul>}
    {status.requirements.some((file) => file.validation === "unresolved") &&
      <p>{t(status.appliesDirectory
        ? "Check which system folder RetroArch uses for this game, then check again here."
        : "Open the emulator to check its firmware, then check again here.")}</p>}
    {unboundXboxDiskFolder(status) && <p>{t("Aster found the Xbox disk in the emulator’s folder. Select it to finish setup.")}</p>}
    {status.importState === "copied" && <p>{t(!automatic && status.sourceUse === "copiedAndActive"
      ? "This profile uses Aster’s copy. You can remove the original if nothing else uses it."
      : "Files copied to the emulator’s folder.")}</p>}
    {status.sourceUse === "originalInUse" && <p>{t("The emulator still uses a file you supplied. Keep the original in place.")}</p>}
    {status.importState === "pendingEmulator" && <p>{t("Firmware installation started. Keep the supplied file until the firmware is ready.")}</p>}
  </div>;
}
