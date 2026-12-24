import { AnimatePresence } from "motion/react";
import { api } from "../api";
import { t } from "../i18n";
import { Layer } from "../input";
import { openAsterSettings, useSettingsRoute } from "../settingsRoute";
import { commitSettings, configuredEmulationPlatforms, offeredRomCount, useStore } from "../store";
import { ActionConfirmation } from "./ActionConfirmation";
import { emulationConsoleName } from "./EmulationConsoleMark";

/** Andrea (E20): games for a console with no emulator yet were found in the ROM folders at startup.
 *  «Set up now» opens the emulation setup for that console only; «Not now» stops asking for it. */
export function NewConsoleOffer() {
  const offer = useStore((state) => state.consoleOffer);
  // The offer can be found while the player is in the emulation setup: what that setup imported or left out
  // is checked again when it closes, so a console just set up, or whose games were all left out, isn't offered.
  const blocked = useStore((state) => state.setupStep !== null || !!state.emulationSetupCount ||
    (!!state.consoleOffer && (configuredEmulationPlatforms(state.settings, state.games).includes(state.consoleOffer.platform)
      || offeredRomCount(state.consoleOffer, state.settings?.aster?.emulation?.excluded) <= 0)));
  const notNow = () => {
    useStore.setState({ consoleOffer: undefined });
    if (!offer) return;
    api.log("info", `emulation: new console offer for ${offer.platform} answered «Not now»`);
    void Promise.resolve(commitSettings((settings) => {
      const emulation = settings.aster?.emulation;
      return emulation ? { ...settings, aster: { ...settings.aster, emulation: { ...emulation,
        dismissedConsoles: [...new Set([...(emulation.dismissedConsoles ?? []), offer.platform])] } } } : settings;
    })).catch(() => undefined);
  };
  const setUp = () => {
    if (offer) api.log("info", `emulation: new console offer for ${offer.platform} accepted, setup opens`);
    openAsterSettings("emulation", "emulation-library-setup");
    useSettingsRoute.setState({ consoleOffer: true });
  };
  return <AnimatePresence>{offer && !blocked && <ActionConfirmation key={offer.platform}
    title={t("Games for {console} were found", { console: t(emulationConsoleName(offer.platform)) })}
    description={t("Set up emulation for this platform now to add them to your library and play them.")}
    confirmLabel={t("Set up now")} cancelLabel={t("Not now")} showCancel initialAction="confirm"
    priority={Layer.modal + 2} close={notNow} confirm={setUp} />}</AnimatePresence>;
}
