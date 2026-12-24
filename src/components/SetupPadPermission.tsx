import { invoke } from "@tauri-apps/api/core";
import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import { isTauri } from "../api";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { padPermissionAfterAnswer, padPermissionShown, padPermissionWantsTurn } from "../setupPadPermission";
import { useStartupTurn } from "../startupSheets";
import { toast, useStore } from "../store";
import { ActionConfirmation } from "./ActionConfirmation";

/** Andrea, 21 Dec: the new setup asks for the controller in elevated game installers together with its terms.
 *  Whoever had Aster before (an update, an older installer) is asked here once. A refused or closed Windows
 *  prompt, or «Not now», leaves it as it was: the question comes back the next time Aster starts. */
export function SetupPadPermission() {
  const [needed, setNeeded] = useState(false);
  // Until Windows answers whether the permission is needed, later startup sheets wait for this one.
  const [checked, setChecked] = useState(!isTauri);
  // The same screens the Steam QR offer waits for, plus a launch: never on top of an update or a game starting.
  const blocked = useStore((state) => state.setupStep !== null || !!state.emulationSetupCount || !!state.consoleOffer
    || state.updateOffer !== null || state.updating !== null || state.launching !== null);
  useEffect(() => {
    if (!isTauri) return;
    void invoke<boolean>("setup_pad_permission_needed").then(setNeeded, () => undefined).finally(() => setChecked(true));
  }, []);
  // Held while blocked too: the sheets after it in the queue never open first and then get covered.
  const turn = useStartupTurn("setup-pad-permission", padPermissionWantsTurn({ checked, needed, blocked }));
  const shown = padPermissionShown({ checked, needed, blocked }, turn);
  const accept = () => {
    setNeeded(padPermissionAfterAnswer().needed);
    void invoke<string>("setup_pad_permission_grant").then((result) => {
      if (result === "granted") toast(t("The controller now works in game installers"), "good");
      else if (result === "cancelled" || result === "failed") toast(t("Windows didn't give the permission. Aster will ask again next time it starts"), "warn");
    }, (error) => toast(errorText(error), "warn"));
  };
  return <AnimatePresence>{shown && <ActionConfirmation key="setup-pad-permission"
    title={t("Use the controller in game installers")}
    description={t("Some games install DirectX or Visual C++ with administrator rights. Accept once and Aster can use your controller there without asking Windows each time. Aster does this only in the setup window in front and only with a physical controller. Windows will ask for permission this one time.")}
    confirmLabel={t("Accept")} cancelLabel={t("Not now")} showCancel initialAction="confirm"
    priority={Layer.modal + 2} close={() => setNeeded(false)} confirm={accept} />}</AnimatePresence>;
}
