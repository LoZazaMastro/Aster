/** The controller shortcuts, shown once to whoever had Aster before they were listed in setup (PadShortcuts.tsx). */
const SEEN = "aster.padShortcutsShown";

/** Whether this PC has shown them, in setup or in the sheet; true when storage is unavailable, so it never comes
 *  back every start. */
export function padShortcutsSeen(): boolean {
  try { return localStorage.getItem(SEEN) === "1"; } catch { return true; }
}

export function rememberPadShortcuts() {
  try { localStorage.setItem(SEEN, "1"); } catch { /* shown again next start at most */ }
}

export type PadShortcutsNoteState = {
  /** Setup was finished on this PC by a version that did not have the step, and the sheet has not been shown. */
  due: boolean;
  /** The startup animation is over and the Home is on screen. */
  ready: boolean;
  /** Something else owns the screen: a setup, an update, a launch, a game. */
  blocked: boolean;
  open: boolean;
};

/** Whether the sheet holds its place in the startup queue: only while it is open or could open at once, so a
 *  save choice after it never waits behind a sheet that is itself waiting for a game to close. */
export function padShortcutsNoteWantsTurn({ due, ready, blocked, open }: PadShortcutsNoteState) {
  return open || (due && ready && !blocked);
}
