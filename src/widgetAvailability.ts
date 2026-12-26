import { useLosslessAvailable } from "./components/losslessScaling";
import { useDiscordSession } from "./discord";
import { useStore } from "./store";
import type { WidgetId } from "./types";

// Only visibility depends on the current session and library. Keep the saved
// choices and layout intact across sign-out, removal and later reinstallation.
export function useWidgetAvailability() {
  const discord = useDiscordSession();
  const lossless = useLosslessAvailable();
  const steam = useStore(s => !!s.accounts?.steam?.connected);
  const apps = useStore(s => s.games.some(game => game.kind === "app" && !game.hidden));
  return (id: WidgetId) => id === "discord" ? discord : id === "steamFriends" ? steam : id === "apps" ? apps : id === "lossless" ? lossless : true;
}
