// ---- Aster's own notifications for Steam friends ----
// Every few seconds Aster looks at the friends list of the running Steam client (the same one Steam's
// own friends window shows) and tells the player what is new: a friend coming online, a message, an
// invite to a game, to a group chat or a call. Nothing is opened or marked as read in Steam.
import { api, isTauri } from "./api";
import { patchAster } from "./aster";
import { t } from "./i18n";
import { notify } from "./notifications";
import { gamesRunning, toast, useStore } from "./store";
import { libraryGame } from "./steamFriendsModel";
import {
  steamFriendChanges, steamFriendNotifySettings as readSettings,
  type SteamFriendEvents, type SteamFriendNotice, type SteamFriendNotifySettings,
} from "./steamFriendNoticeModel";

declare module "./types" {
  interface AsterSettings { steamFriendNotify?: Partial<SteamFriendNotifySettings> }
}

export function steamFriendNotifySettings(): SteamFriendNotifySettings {
  return readSettings(useStore.getState().settings?.aster?.steamFriendNotify);
}

export async function setSteamFriendNotify(patch: Partial<SteamFriendNotifySettings>) {
  await patchAster({ steamFriendNotify: { ...steamFriendNotifySettings(), ...patch } })
    .catch(() => toast(t("Could not save changes"), "warn"));
}

export function showSteamFriendNotice(notice: SteamFriendNotice) {
  const { name, avatar: icon } = notice;
  switch (notice.kind) {
    case "online":
      return notify({ key: "{name} is online", vars: { name } }, "good", "steamFriends", false, { icon, detail: name, kind: "friend" });
    case "message":
      // A name is never translated: as plain text a name like «Online» would be rewritten.
      return notice.text
        ? notify({ key: "{name}", vars: { name } }, "info", "steamFriends", false, { icon, detail: notice.text, kind: "message" })
        : notify({ key: "New message from {name}", vars: { name } }, "info", "steamFriends", false, { icon, detail: name, kind: "message" });
    case "game": {
      const game = libraryGame(useStore.getState().games, notice.appid);
      return game
        ? notify({ key: "{name} invited you to play {game}", vars: { name, game: game.name } }, "info", "steamFriends", false,
          { icon, detail: game.name, kind: "invite", gameId: game.id })
        : notify({ key: "{name} invited you to play", vars: { name } }, "info", "steamFriends", false, { icon, kind: "invite" });
    }
    case "room":
      return notice.group
        ? notify({ key: "{name} invited you to {group}", vars: { name, group: notice.group } }, "info", "steamFriends", false,
          { icon, detail: notice.group, kind: "invite" })
        : notify({ key: "{name} invited you to a group chat", vars: { name } }, "info", "steamFriends", false, { icon, kind: "invite" });
    case "call":
      return notify({ key: "{name} is calling you", vars: { name } }, "info", "steamFriends", false, { icon, kind: "invite" });
  }
}

const POLL = 10_000;
let last: { account: string; read: SteamFriendEvents } | null = null;
let reading = false;

function account() {
  const steam = useStore.getState().accounts?.steam;
  return steam?.connected ? "steam:" + (steam.revision ?? 0) : undefined;
}

// One line when the watch changes state, and one for every notice shown: its kind, never who or what.
let said = "";
function say(line: string) {
  if (line === said) return;
  said = line;
  api.log("info", "Steam friend notices: " + line);
}

async function poll() {
  if (reading) return;
  const owner = account();
  const settings = steamFriendNotifySettings();
  const wanted = settings.online || settings.messages || settings.games || settings.chats;
  // While a game is played Aster stays quiet, like its Discord notifications: what arrives then
  // stays in Steam, and the list is learnt again once the game is over.
  if (!owner || !wanted || gamesRunning(useStore.getState()).length) {
    say(!owner ? "paused, Aster is not signed in to Steam" : !wanted ? "paused, every kind is turned off in Settings"
      : "paused while a game runs");
    last = null;
    return;
  }
  reading = true;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const read = await invoke<SteamFriendEvents>("steam_friend_events").catch(() => null);
    // Steam closed or restarting, or another account: start again from what is there next time.
    if (!read || account() !== owner || gamesRunning(useStore.getState()).length) {
      say(!read ? "nothing read from Steam (the reason is in the line «Steam friend events»)" : "read dropped, the account or a game changed meanwhile");
      last = null;
      return;
    }
    const before = last?.account === owner ? last.read : null;
    last = { account: owner, read };
    const notices = steamFriendChanges(before, read, steamFriendNotifySettings());
    for (const notice of notices) showSteamFriendNotice(notice);
    const kinds = settings.online + "/" + settings.messages + "/" + settings.games + "/" + settings.chats;
    if (notices.length) {
      api.log("info", "Steam friend notices: shown " + notices.map(notice => notice.kind + (notice.kind === "message" && notice.text ? "+preview" : "")).join(", "));
    } else say((before ? "watching" : "first read, nothing is announced yet") + ", online/messages/games/chats=" + kinds);
  } finally {
    reading = false;
  }
}

if (typeof window !== "undefined" && isTauri) window.setInterval(() => void poll(), POLL);
