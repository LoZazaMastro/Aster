import { t } from "../i18n";
import { requestShellPowerAction } from "../shellPower";
import { ActionConfirmation } from "./ActionConfirmation";

export const SYSTEM_POWER_ACTIONS = {
  restart: { id: "system-restart", label: "Restart the system", title: "Restart the system?", confirm: "Restart",
    description: "Restart Windows after saving Aster’s settings.", icon: "rotate-clockwise" },
  shutdown: { id: "system-shutdown", label: "Shut down the system", title: "Shut down the system?", confirm: "Power off",
    description: "Shut down Windows after saving Aster’s settings.", icon: "power" },
  quit: { id: "system-quit", label: "Quit Aster", title: "Quit Aster?", confirm: "Exit",
    description: "Close Aster and leave Windows running.", icon: "logout" },
} as const;

export type SystemPowerAction = keyof typeof SYSTEM_POWER_ACTIONS;

export function ShellPowerConfirmation({ action, close, onConfirm, priority }: {
  action: SystemPowerAction; close: () => void; onConfirm?: () => void; priority: number;
}) {
  const copy = SYSTEM_POWER_ACTIONS[action];
  return <ActionConfirmation title={t(copy.title)} confirmLabel={t(copy.confirm)} danger showCancel priority={priority}
    description={t(copy.description)}
    close={close} confirm={() => { close(); onConfirm?.(); requestShellPowerAction(action); }} />;
}
