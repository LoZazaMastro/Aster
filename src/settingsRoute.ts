import type { BatchId } from "./backgroundBatches";
import { create } from "zustand";
import { useStore, type View } from "./store";

export type SettingsCategory = "appearance" | "library" | "artwork" | "gameThemes" | "emulation" | "accounts" | "music" | "cinema" | "audio" | "devices" | "video" | "center" | "gaming" | "system";
type Request = { category: SettingsCategory; rowId?: string; batch?: BatchId };
type Origin = { view: View; mediaFromHome: boolean; mediaFolderId: string | null };
/** `consoleOffer`: the Settings open the emulation setup for the console offered at startup (Andrea, E20). */
export const useSettingsRoute = create<{ request: Request | null; origin: Origin | null; consoleOffer?: boolean }>(() => ({ request: null, origin: null }));

export function openAsterSettings(category?: SettingsCategory, rowId?: string, batch?: BatchId) {
  const state = useStore.getState();
  const origin = !category ? null : state.view === "settings" ? useSettingsRoute.getState().origin : {
    view: state.view, mediaFromHome: state.mediaFromHome, mediaFolderId: state.mediaFolderId,
  };
  useSettingsRoute.setState({ request: category ? { category, rowId, batch } : null, origin });
  useStore.setState({ view: "settings", overlay: null, detailsId: null, detailsBackToSearch: false, mediaFromHome: false, mediaFolderId: null });
}

export function returnFromSettings() {
  const { origin } = useSettingsRoute.getState();
  if (!origin) return false;
  useSettingsRoute.setState({ request: null, origin: null });
  useStore.setState(origin);
  return true;
}
