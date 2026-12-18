import { AnimatePresence } from "motion/react";
import { openEmulatorSetup } from "../emulator";
import { errorText, t } from "../i18n";
import { markXemuOpenedOnce, toast, useStore } from "../store";
import { AccountCard } from "./AccountCard";
import { EmulatorMark } from "./EmulatorMark";

/** Andrea, 11 Dec: an original Xbox game started before Xemu was ever opened only brings up Xemu's own
 *  setup. Before the first one, this card (the Xemu card of Settings) asks to open Xemu once with the same
 *  command as «Open emulator» there, come back with B, close the card and start the game. */
export function XemuFirstRun() {
  const profile = useStore((state) => state.xemuFirstRun
    ? state.settings?.aster?.emulatorProfiles?.find((item) => item.id === state.xemuFirstRun) : undefined);
  const close = () => useStore.setState({ xemuFirstRun: undefined });
  return <AnimatePresence>{profile && <AccountCard key="xemu-first-run" service={t("Emulators and ROMs")}
    artwork={<EmulatorMark preset="xemu" />} title={t("Before your first Xbox game")}
    intro={t("Press the button below to open Xemu once. When it has opened and you reach its main menu, press B on your controller to come back to Aster. Then close this window and start your game.")}
    onClose={close} actions={[
      { id: "open", icon: "play", label: t("Open emulator"), run: () => {
        void openEmulatorSetup(profile.executable, profile.preset === "xemu" ? profile.arguments : undefined)
          .then(markXemuOpenedOnce, (error) => toast(errorText(error), "warn"));
      } },
    ]} />}</AnimatePresence>;
}
