import type { EmulatorBiosStatus } from "../emulator";
import { t } from "../i18n";

function regionalSegaCd(status: EmulatorBiosStatus) {
  return status.need === "conditional" && status.requirements.some(file => file.label.startsWith("Sega CD BIOS ("));
}

export function firmwareIssueLabel(status?: EmulatorBiosStatus): string | undefined {
  if (status && regionalSegaCd(status) && !status.requirements.some(file => file.found)) {
    return status.requirements.some(file => file.validation === "unresolved")
      ? t("BIOS or firmware to check") : t("Choose a Sega CD BIOS for your game’s region");
  }
  const missing = status?.requirements.filter((file) => file.need === "required" && !file.found);
  if (!missing?.length) return undefined;
  return t(missing.some((file) => file.validation === "unresolved" || file.validation === "candidate")
    ? "BIOS or firmware to check"
    : "Required BIOS or firmware missing");
}

export function EmulatorBiosRequirements({ status }: { status: EmulatorBiosStatus }) {
  const segaCd = regionalSegaCd(status);
  const heading = firmwareIssueLabel(status) ?? t(segaCd ? "Only the BIOS for your disc’s region is required"
    : status.need === "required" ? "Required BIOS and firmware found"
    : status.need === "optional" ? "Optional BIOS and firmware"
    : status.need === "conditional" ? "BIOS depends on the game or core"
    : "No BIOS needed for standard use");
  return <div className="emulator-bios-status" role="status">
    <strong>{heading}</strong>
    {status.requirements.length > 0 && <ul>{status.requirements.map((file) => {
      const name = segaCd ? t(file.label) + " · " + file.filenames[0] : file.filenames?.join(", ") || t(file.label);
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
    {status.importState === "copied" && <p>{t("Files copied to the emulator’s folder.")}</p>}
    {status.importState === "pendingEmulator" && <p>{t("Firmware installation started. Keep the supplied file until the firmware is ready.")}</p>}
  </div>;
}
