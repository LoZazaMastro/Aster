import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useControllerBatteries } from "../controllerBatteryState";
import { t } from "../i18n";
import { ControllerStatus } from "./ControllerStatus";
import "./controller-batteries.css";

export function ControllerBatteries() {
  const pads = useControllerBatteries();
  const reduced = useReducedMotion();
  const transition = { duration: reduced ? 0 : .18 };
  const withBattery = pads.filter(({ battery }) => battery.kind !== "wired" && battery.kind !== "noBattery");

  return (
    <AnimatePresence initial={false}>
      {withBattery.length > 0 && (
        <motion.span className="controller-batteries" key="controller-batteries"
          initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition}>
          <AnimatePresence initial={false}>
            {withBattery.map(({ id, player, name, battery, profile }) => {
              const label = name ? t("Controller {number}, {device}", { number: player, device: name }) : t("Controller {number}", { number: player });

              // Request 114: the same marks and text as the connection notice, in place of the player number.
              return (
                <motion.span key={id} className="controller-battery-slot" data-controller-id={id} data-player={player} data-battery-kind={battery.kind}
                  initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition}>
                  <ControllerStatus className="controller-batteries-item" profile={profile} battery={battery} label={label} />
                </motion.span>
              );
            })}
          </AnimatePresence>
        </motion.span>
      )}
    </AnimatePresence>
  );
}
