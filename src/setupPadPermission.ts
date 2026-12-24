/** When the question about the controller in game installers shows (SetupPadPermission.tsx). */
export type PadPermissionState = {
  /** Windows has answered whether the permission is missing. */
  checked: boolean;
  /** Missing, and neither «Not now» nor an answer has closed it in this run of Aster. */
  needed: boolean;
  /** Something else owns the screen: the first setup, an emulator setup, a console offer, an update, a launch. */
  blocked: boolean;
};

/** Whether the question holds its place in the startup queue. While it is undecided, or waiting behind something
 *  else, the sheets after it wait too, so two sheets never open on top of each other. */
export function padPermissionWantsTurn({ checked, needed }: PadPermissionState) {
  return !checked || needed;
}

/** Whether the question is on screen now. */
export function padPermissionShown(state: PadPermissionState, turn: boolean) {
  return state.checked && state.needed && !state.blocked && turn;
}

/** What is left after an answer: the question never comes back in this run, whatever Windows said. */
export function padPermissionAfterAnswer(): Pick<PadPermissionState, "needed"> {
  return { needed: false };
}
