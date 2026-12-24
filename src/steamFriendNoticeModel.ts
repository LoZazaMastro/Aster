// Steam friends notifications: what changed between two reads of Steam's friends list.
// Pure logic, no store and no React, so it runs in tests.

export type SteamFriendNotifySettings = {
  /** A friend comes online. */
  online: boolean;
  /** A new chat message. */
  messages: boolean;
  /** An invite to join a game. */
  games: boolean;
  /** An invite to a group chat or voice channel, or a friend calling. */
  chats: boolean;
};
export const STEAM_FRIEND_NOTIFY_DEFAULTS: SteamFriendNotifySettings = { online: true, messages: true, games: true, chats: true };

/** One read, as `steam_friend_events` returns it. Friends are named by the widget's per-account key. */
export type SteamFriendEvents = {
  people: { key: string; name: string; avatar?: string | null; online: boolean }[];
  messages: { key: string; count: number; at: number; text?: string | null }[];
  games: { key: string; appid: number; at: number }[];
  rooms: { key: string; at: number; group?: string | null }[];
  calls: string[];
};

export type SteamFriendNotice = {
  kind: "online" | "message" | "game" | "room" | "call";
  key: string;
  name: string;
  avatar: string | null;
  text?: string | null;
  appid?: number;
  group?: string | null;
};

/** More friends than this coming online at once is Steam reconnecting, not news. */
const ONLINE_BURST = 5;
/** A busy moment still never fills the screen: the rest stays in Steam. */
const MOST_PER_READ = 6;

export function steamFriendChanges(before: SteamFriendEvents | null, after: SteamFriendEvents,
  settings: SteamFriendNotifySettings): SteamFriendNotice[] {
  // The first read only learns what is already there: an old unread message is not new.
  if (!before) return [];
  const people = new Map(after.people.map(person => [person.key, person]));
  const who = (key: string) => people.get(key);
  const notices: SteamFriendNotice[] = [];
  const add = (notice: Omit<SteamFriendNotice, "name" | "avatar">) => {
    const person = who(notice.key);
    if (person) notices.push({ ...notice, name: person.name, avatar: person.avatar ?? null });
  };

  if (settings.online) {
    const wasOnline = new Set(before.people.filter(person => person.online).map(person => person.key));
    const arrived = after.people.filter(person => person.online && !wasOnline.has(person.key));
    if (arrived.length <= ONLINE_BURST) for (const person of arrived) add({ kind: "online", key: person.key });
  }
  if (settings.messages) for (const message of after.messages) {
    const old = before.messages.find(entry => entry.key === message.key);
    if (!old || message.count > old.count || message.at > old.at) add({ kind: "message", key: message.key, text: message.text ?? null });
  }
  if (settings.games) for (const invite of after.games) {
    if (!before.games.some(entry => entry.key === invite.key && entry.at === invite.at && entry.appid === invite.appid))
      add({ kind: "game", key: invite.key, appid: invite.appid });
  }
  if (settings.chats) {
    for (const invite of after.rooms) {
      if (!before.rooms.some(entry => entry.key === invite.key && entry.at === invite.at))
        add({ kind: "room", key: invite.key, group: invite.group ?? null });
    }
    for (const key of after.calls) if (!before.calls.includes(key)) add({ kind: "call", key });
  }
  // Invites and calls first: they expire, a message or a friend online can wait.
  const order = { call: 0, game: 1, room: 2, message: 3, online: 4 } as const;
  return notices.sort((a, b) => order[a.kind] - order[b.kind]).slice(0, MOST_PER_READ);
}

/** Saved settings merged over the defaults; anything that is not a boolean is ignored. */
export function steamFriendNotifySettings(saved: unknown): SteamFriendNotifySettings {
  const value = saved && typeof saved === "object" ? saved as Record<string, unknown> : {};
  const pick = (id: keyof SteamFriendNotifySettings) => typeof value[id] === "boolean" ? value[id] as boolean : STEAM_FRIEND_NOTIFY_DEFAULTS[id];
  return { online: pick("online"), messages: pick("messages"), games: pick("games"), chats: pick("chats") };
}
