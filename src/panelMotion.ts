import { useState } from "react";
import { useReducedMotion } from "motion/react";
import { ease, screenEntryDuration, screenEntryScale } from "./motion";

/** A Settings snapshot owns the entire page, including any panels mounted during its update. */
export function usePanelEntry() {
  const [snapshot] = useState(() => document.documentElement.classList.contains("is-settings-navigating"));
  const reduced = useReducedMotion();
  return !snapshot && !reduced;
}

export function panelEntry(animated: boolean) {
  return {
    initial: animated ? { opacity: 0, scale: screenEntryScale } : false as const,
    animate: { opacity: 1, scale: 1 },
    exit: { opacity: animated ? 0 : 1, scale: animated ? screenEntryScale : 1 },
    transition: { duration: animated ? screenEntryDuration : 0, ease },
  };
}
