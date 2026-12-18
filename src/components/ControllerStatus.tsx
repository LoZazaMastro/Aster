import { t } from "../i18n";
import { displayedControllerPercent } from "../controllerBatteryState";
import type { ControllerBattery, PadProfile } from "../padProfiles";
import { AsterIcon } from "./AsterIcon";
import { BatteryMeter } from "./BatteryMeter";
import { PadHomeGlyph } from "./Glyph";

const LEVEL_FILLS = { empty: 0, low: 30, medium: 70, full: 100 };
const levelLabels = { empty: "Battery empty", low: "Battery low", medium: "Battery medium", full: "Battery full" } as const;

// A pad may report only the midpoint of each ten-point band. The last band
// fills the whole bar. Even a small positive reading keeps one visible step.
function controllerFill(battery: ControllerBattery) {
  if (battery.kind === "level") return LEVEL_FILLS[battery.level];
  if (battery.kind !== "percent" || !Number.isFinite(battery.percent) || battery.percent < 0) return null;
  return battery.percent === 0 ? 0 : Math.min(100, 10 * (1 + Math.floor(battery.percent / 10)));
}

function batteryLabel(battery: ControllerBattery, fill: number | null) {
  switch (battery.kind) {
    case "wired": return t("Wired power");
    case "noBattery": return t("No battery");
    case "unknown": return t("Battery level unavailable");
    case "charging": return t("Charging");
    case "level": return t(levelLabels[battery.level]);
    case "percent": {
      if (fill === null) return t(battery.charging ? "Charging" : "Battery level unavailable");
      const level = fill === 0 ? "empty" : fill === 100 ? "full" : displayedControllerPercent(battery.percent) <= 20 ? "low" : "medium";
      const label = t(levelLabels[level]);
      return battery.charging ? `${t("Charging")} · ${label}` : label;
    }
  }
}

/** Whether the pad has a Home button of its own to show (else only the generic controller). */
export const hasOwnHome = (profile: PadProfile) =>
  profile.home !== "generic" || profile.family === "nintendo" || profile.model === "8bitdo-ultimate-2c-wireless";

/**
 * Request 105, and 114 for the Control Center: in one row, evenly spaced, the Home mark of a controller
 * that has one of its own, the generic controller and the same battery bar in both surfaces.
 */
export function ControllerStatus({ profile, battery, className, label }: {
  profile: PadProfile;
  battery: ControllerBattery;
  className: string;
  label: string;
}) {
  const percent = battery.kind === "percent" ? displayedControllerPercent(battery.percent) : null;
  const fill = controllerFill(battery);
  const status = batteryLabel(battery, fill);
  const summary = t("{controller}: {status}", { controller: label, status });
  const charging = battery.kind === "charging" || (battery.kind === "percent" && battery.charging);
  // Andrea, 14 Dec: «se la batteria non viene rilevata è inutile che si mette l'icona della batteria con il punto
  // interrogativo, non metterla e basta». A charge that cannot be read shows no battery at all.
  const shown = fill !== null || charging;
  // The same bands as the battery in the top bar.
  const band = percent !== null ? (percent <= 20 ? "low" : percent <= 40 ? "medium" : "high")
    : battery.kind === "level" && (battery.level === "empty" || battery.level === "low") ? "medium" : undefined;
  const meterState = fill === 0 && !charging ? "empty" : battery.kind;
  return <span className={`${className} controller-battery controller-status`} data-charge-band={band} data-meter-state={meterState}
    role="img" aria-label={summary} title={summary}>
    {hasOwnHome(profile) && <PadHomeGlyph profile={profile} />}
    <span className="controller-status-pad"><AsterIcon name="gamepad" viewBox="1 4 22 17" /></span>
    {shown && <BatteryMeter fill={fill} charging={charging} framed />}
  </span>;
}
