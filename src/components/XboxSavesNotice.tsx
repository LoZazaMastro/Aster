import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import { create } from "zustand";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { t } from "../i18n";
import { Layer } from "../input";
import { useStartupTurn } from "../startupSheets";
import { gamesRunning, useStore } from "../store";
import { ActionConfirmation } from "./ActionConfirmation";

/** The xemu.toml whose saves xbased can bring over, until the player has read where to find them. */
export const useXboxSavesNotice = create<{ from?: string }>(() => ({}));

/** Aster keeps the note in a file of its own (xbased_setup.rs): read at start, and when the games are moved. */
export async function readXboxSavesNote() {
  if (!isTauri()) return;
  const from = await invoke<string | null>("xbox_saves_note").catch(() => null);
  if (from) useXboxSavesNotice.setState({ from });
}

/**
 * Andrea, 21 Dec: after the original Xbox games move from xemu to xbased, the saves are still in xemu's
 * hard disk. Only xbased itself can bring them over (it signs them again for its console), from its
 * Memory menu, so Aster says once which file to choose there: in its turn among the startup sheets,
 * never over a setup, an update, a launch or a game.
 */
export function XboxSavesNotice({ ready }: { ready: boolean }) {
  const from = useXboxSavesNotice((state) => state.from);
  const [open, setOpen] = useState(false);
  useEffect(() => { void readXboxSavesNote(); }, []);
  const blocked = useStore((state) => state.setupStep !== null || state.launching !== null || gamesRunning(state).length > 0
    || !!state.emulationSetupCount || !!state.consoleOffer || state.updateOffer !== null || state.updating !== null);
  const turn = useStartupTurn("xbox-saves", open || (!!from && ready && !blocked));
  useEffect(() => { if (turn && from) setOpen(true); }, [turn, from]);
  const done = () => {
    setOpen(false);
    useXboxSavesNotice.setState({ from: undefined });
    if (isTauri()) void invoke("xbox_saves_note_read").catch(() => {});
  };
  return <AnimatePresence>{open && from && <ActionConfirmation key="xbox-saves"
    title={t("Your Xbox games now use xbased")}
    description={t("To bring over your xemu saves, open xbased, go to Memory, choose Import xemu and pick {file}.", { file: from })}
    confirmLabel={t("OK")} priority={Layer.modal + 2} close={done} confirm={done} />}</AnimatePresence>;
}
