import { openAsterSettings, useSettingsRoute } from "./settingsRoute";
import { useStore } from "./store";

/**
 * X on Settings › Screensaver (Andrea, 9 Dec): the screensaver shows over the Home, where it lives, at once,
 * and waking it returns to the same row of Settings, with Back still leading where it led before.
 */
const listeners = new Set<() => void>();
let back: (() => void) | null = null;
/** The Home's fade in, before the screensaver dissolves the chrome. */
const AFTER_VIEW_MS = 450;

export function previewScreensaver(restoreFocus: () => void) {
  const origin = useSettingsRoute.getState().origin;
  back = () => {
    openAsterSettings("appearance", "ambient");
    useSettingsRoute.setState({ origin });
    restoreFocus();
  };
  useStore.setState({ view: "home", overlay: null, detailsId: null });
  window.setTimeout(() => { for (const listener of listeners) listener(); }, AFTER_VIEW_MS);
}

/** The screensaver woke: after a preview, back to Settings. */
export function endScreensaverPreview() {
  const done = back;
  back = null;
  done?.();
}

export function onScreensaverPreview(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
