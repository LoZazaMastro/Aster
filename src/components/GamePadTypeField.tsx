import { useState } from "react";
import type { ControllerDriverId } from "../controllerDrivers";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { openAsterSettings } from "../settingsRoute";
import { ActionConfirmation } from "./ActionConfirmation";
import { controllerDriverRow } from "./ControllerDriverRows";
import { useHints } from "./Hints";
import { PreferenceDropdown } from "./PreferenceDropdown";
import { Xbox360Icon, XboxOneIcon } from "./Xbox360PadIcon";

export type XboxPadType = "xboxone" | "xbox360";

/**
 * «Controller type» among a game's Properties, under «Use controller as Xbox One controller» while that is on:
 * the dropdown Settings uses, full width like the fields beside it.
 */
export function GamePadTypeField({ type, selected, open, onOpen, onClose, onSelect, onChoose }: {
  type: XboxPadType; selected: boolean; open: boolean;
  onOpen: () => void; onClose: () => void; onSelect: () => void; onChoose: (type: XboxPadType) => void;
}) {
  const [focus, setFocus] = useState<string>(type);
  const options = [{ id: "xboxone", label: t("Xbox One") }, { id: "xbox360", label: t("Xbox 360") }];
  const choose = (id: string) => {
    onClose();
    if (id !== type) onChoose(id === "xbox360" ? "xbox360" : "xboxone");
  };
  const show = () => {
    setFocus(type);
    onSelect();
    onOpen();
  };
  useInput((action) => {
    if (action === "b") return onClose();
    if (action === "a") return choose(focus);
    if (action === "up" || action === "down") {
      const at = options.findIndex((option) => option.id === focus);
      const next = options[at + (action === "up" ? -1 : 1)];
      return next ? setFocus(next.id) : "edge";
    }
    return "silent";
  }, Layer.modal, open);
  useHints([["a", "Select"], ["b", "Back"]], Layer.modal, open);
  return <div className="game-launch-options-control" data-game-menu-action="property-pad-type">
    <PreferenceDropdown id="property-pad-type" label={t("Controller type")} leading={type === "xbox360" ? <Xbox360Icon /> : <XboxOneIcon />}
      selected={type} options={options} open={open} focused={selected} optionFocus={focus}
      onOpen={() => open ? onClose() : show()} onFocus={onSelect} onFocusOption={setFocus} onSelect={choose} onDismiss={onClose} />
  </div>;
}

/** Shown when the pad a game was asked to see needs a driver that is not installed: says so and offers the way there. */
export function ControllerDriverNeeded({ id, close }: { id: ControllerDriverId; close: () => void }) {
  return <ActionConfirmation
    title={t(id === "xbox-360" ? "The Xbox 360 controller driver is not installed" : "The Xbox One controller driver is not installed")}
    description={t("Install it in Settings > Devices > Controller drivers, then turn this option on again.")}
    confirmLabel={t("Open Settings")} priority={Layer.modal + 1} showCancel initialAction="confirm" close={close}
    confirm={() => { close(); openAsterSettings("devices", controllerDriverRow(id)); }} />;
}
