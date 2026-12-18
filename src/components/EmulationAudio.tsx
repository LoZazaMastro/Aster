import { useLayoutEffect, useState } from "react";
import { t } from "../i18n";
import { useInput } from "../input";
import type { EmulationAudioLayout } from "../types";
import { AsterIcon } from "./AsterIcon";
import type { EmulationControlFocus } from "./EmulationGraphicsControls";
import { useHints } from "./Hints";
import { PreferenceDropdown } from "./PreferenceDropdown";

export const EMULATION_AUDIO_LAYOUTS: readonly EmulationAudioLayout[] = ["stereo", "surround51", "surround71"];
export type AudioChoice = EmulationAudioLayout | "native" | "inherit";
export const EMULATION_AUDIO_LABELS: Record<AudioChoice, string> = {
  native: "Automatic",
  inherit: "Use the shared audio format",
  stereo: "Stereo",
  surround51: "Surround 5.1",
  surround71: "Surround 7.1",
};

export function EmulationAudio({ value, layouts, focus, open, onOpen, onClose, choose, priority, profile, disabled }: {
  value: AudioChoice;
  layouts: readonly EmulationAudioLayout[];
  focus: EmulationControlFocus;
  open: boolean;
  onOpen: () => void;
  onClose: () => void;
  choose: (value: AudioChoice) => void;
  priority: number;
  profile?: boolean;
  disabled?: boolean;
}) {
  const [optionFocus, setOptionFocus] = useState<AudioChoice>(value);
  const choices: AudioChoice[] = profile ? ["inherit", "native", ...layouts] : ["native", ...layouts];
  const selected = choices.includes(value) ? value : choices[0];
  const current = choices.includes(optionFocus) ? optionFocus : selected;
  const label = t("Emulation audio");
  const detail = t(profile ? "Choose how this emulator outputs sound." : "Applies to compatible emulators.");
  const select = (value: AudioChoice) => { choose(value); onClose(); return "silent" as const; };
  const show = () => { if (!disabled) { setOptionFocus(selected); onOpen(); } };
  useLayoutEffect(() => {
    if (open) setOptionFocus(selected);
  }, [open, selected]);
  useInput((action, repeat) => {
    if (action === "b" && !repeat) { onClose(); return "silent"; }
    if (action === "a" && !repeat) return select(current);
    if (action === "up" || action === "down") {
      const next = choices[choices.indexOf(current) + (action === "up" ? -1 : 1)];
      return next ? setOptionFocus(next) : "edge";
    }
    return "silent";
  }, priority, open && !disabled);
  useHints([["b", "Back"], ["a", "Select"]], priority, open && !disabled);

  return <li className="emulation-graphics-choice emulation-audio-choice">
    <PreferenceDropdown id="audio-layout" label={label} selected={selected}
      options={choices.map(id => ({ id, label: t(EMULATION_AUDIO_LABELS[id]) }))}
      open={open} focused={focus.tabIndex === 0} optionFocus={current}
      onOpen={show} onDismiss={onClose} onFocus={focus.onFocus}
      onFocusOption={id => setOptionFocus(id as AudioChoice)} onSelect={id => select(id as AudioChoice)}
      trigger={attributes => <button type="button" className={"aster-row emulation-audio-control" + (focus.tabIndex === 0 && !open ? " is-focused" : "")}
        {...focus} {...attributes} tabIndex={open ? -1 : focus.tabIndex} disabled={disabled}>
        <span className="emulation-graphics-choice-icon" aria-hidden="true"><AsterIcon name="audioOutput" /></span>
        <span className="emulation-graphics-choice-text"><strong>{label}</strong><small>{detail}</small></span>
        <span className="emulation-audio-value">{t(EMULATION_AUDIO_LABELS[selected])}</span>
      </button>} />
  </li>;
}
