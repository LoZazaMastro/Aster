export const HOME_BUTTONS = [
  ["home"],
  ["view", "menu"],
  ["view", "l3"],
  ["view", "r3"],
  ["menu", "l3"],
  ["menu", "r3"],
] as const;

export function homeShortcutIndex(index?: number) {
  return index !== undefined && Number.isInteger(index) && index >= 0 && index < HOME_BUTTONS.length ? index : 0;
}

const browserIndex = { view: 8, menu: 9, l3: 10, r3: 11, home: 16 } as const;

export function homeButtonsDown(index: number, touchpad: boolean, pressed: (button: number) => boolean) {
  return HOME_BUTTONS[homeShortcutIndex(index)].every(key => pressed(key === "view" && touchpad ? 17 : browserIndex[key]));
}

/** A chord that opened Home cannot also select a Menu item as its buttons come up. */
export function chordOwnsInput(index: number, wasDown: boolean, touchpad: boolean, pressed: (button: number) => boolean) {
  const keys = HOME_BUTTONS[homeShortcutIndex(index)];
  if (keys.length !== 2) return false;
  return wasDown ? keys.some(key => pressed(key === "view" && touchpad ? 17 : browserIndex[key]))
    : homeButtonsDown(index, touchpad, pressed);
}
