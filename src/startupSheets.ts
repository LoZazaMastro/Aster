import { useEffect } from "react";
import { create } from "zustand";

/** Sheets Aster opens on its own (the controller permission, the Steam QR, where the Xbox saves are, the controller
 *  shortcuts after an update, a save choice left by a game that closed) open one at a time, in this order. A sheet waiting its turn opens when
 *  the one before it closes. */
export const STARTUP_SHEETS = ["setup-pad-permission", "steam-qr-offer", "xbox-sign-in-offer", "xbox-saves", "pad-shortcuts", "save-conflict"] as const;
export type StartupSheet = (typeof STARTUP_SHEETS)[number];

/** The sheet whose turn it is among the ones waiting or open, whatever order they asked in. */
export function startupSheetInTurn(waiting: readonly StartupSheet[]): StartupSheet | undefined {
  return STARTUP_SHEETS.find((item) => waiting.includes(item));
}

const useSheets = create<{ waiting: StartupSheet[] }>(() => ({ waiting: [] }));

/** Whether `sheet`, which wants to open, may open now: true once no sheet before it in the order is waiting or open.
 *  An open sheet keeps its turn until it no longer wants to be open. */
export function useStartupTurn(sheet: StartupSheet, wants: boolean) {
  useEffect(() => {
    if (!wants) return;
    useSheets.setState(({ waiting }) => ({ waiting: waiting.includes(sheet) ? waiting : [...waiting, sheet] }));
    return () => useSheets.setState(({ waiting }) => ({ waiting: waiting.filter((item) => item !== sheet) }));
  }, [sheet, wants]);
  return useSheets((state) => wants && startupSheetInTurn(state.waiting) === sheet);
}
