import { useEffect, type ReactNode } from "react";
import { isTauri } from "../api";
import { installControllerDriver, refreshControllerDrivers, useControllerDrivers, type ControllerDriverId, type ControllerDriverProgress } from "../controllerDrivers";
import { Progress } from "../design/Progress";
import { errorText, t } from "../i18n";
import { toast } from "../store";
import { Xbox360Icon, XboxOneIcon } from "./Xbox360PadIcon";
import "./controller-driver-rows.css";

type DriverRow = { kind: "button"; id: string; label: string; description: string; value: ReactNode; leading: ReactNode; run: () => void };

export const controllerDriverRow = (id: ControllerDriverId) => `controller-driver-${id}`;

const COPY: Record<ControllerDriverId, { name: string; installed: string; help: string; restart: string }> = {
  "xbox-one": {
    name: "Xbox One controller driver", installed: "Xbox One driver installed", restart: "Xbox One driver installed · restart the PC to finish",
    help: "Lets a game see your controller as an Xbox One controller. Made by Chase Payne (libvirtualgamepad), signed by SignPath Foundation for Vibepollo.",
  },
  "xbox-360": {
    name: "Xbox 360 controller driver", installed: "Xbox 360 driver installed", restart: "Xbox 360 driver installed · restart the PC to finish",
    help: "Lets a game see your controller as an Xbox 360 controller, for older games. Made by Vadym Hrynchyshyn (usbip-win2), signed by Microsoft.",
  },
};

// Tabler «check».
const CHECK = <svg className="aster-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor"
  strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round"><path d="M5 12l5 5l10 -10" /></svg>;

const PHASES: Record<ControllerDriverProgress["phase"], string> = {
  download: "Downloading the driver…", verify: "Checking the driver…",
  consent: "Waiting for your permission in the Windows prompt…", install: "Installing the driver…",
};

// The download is the only part with a measure; the steps after it each move the bar on.
function percent(progress: ControllerDriverProgress) {
  if (progress.phase === "download") return progress.total ? 70 * progress.received / progress.total : 0;
  return progress.phase === "verify" ? 75 : progress.phase === "consent" ? 82 : 92;
}

async function install(id: ControllerDriverId) {
  try {
    const restart = await installControllerDriver(id);
    toast(t(restart ? COPY[id].restart : COPY[id].installed), "good", "system");
  } catch (error) {
    toast(errorText(error), "warn", "system");
  }
}

/** Settings > Devices > «Controller drivers»: one row for each driver, to install it or to see that it is there. */
export function useControllerDriverRows(): DriverRow[] {
  const { drivers, progress, error } = useControllerDrivers();
  useEffect(() => { void refreshControllerDrivers(); }, []);
  if (!isTauri || !drivers) return [];
  return drivers.map((driver): DriverRow => {
    const copy = COPY[driver.id];
    const working = progress?.id === driver.id ? progress : null;
    const installed = driver.state === "installed";
    const failed = !working && error?.id === driver.id ? t(error.text) : "";
    const icon = driver.id === "xbox-one" ? <XboxOneIcon /> : <Xbox360Icon />;
    return {
      kind: "button", id: controllerDriverRow(driver.id),
      label: t(copy.name),
      // Beside the list, like every other explanation, with the row's own icon.
      description: working ? t(PHASES[working.phase]) : failed || (installed && driver.version ? `${t(copy.help)} ${t("Version {version}", { version: driver.version })}` : t(copy.help)),
      leading: icon,
      value: working ? <Progress className="controller-driver-progress" value={percent(working)} label={t(PHASES[working.phase])} />
        : installed ? <span className="controller-driver-state">{t("Installed")}{CHECK}</span>
        : driver.state === "restart" ? t("Restart the PC to finish")
        : <span className="ui-button is-tonal controller-driver-install">{t("Install")}</span>,
      run: () => { if (!installed && driver.state !== "restart" && !progress) void install(driver.id); },
    };
  });
}
