import type { DiscordEntry, DiscordFriend, DiscordWidgetState } from "./discord";

type GameActivity = Pick<DiscordEntry, "gameName" | "recentGame" | "status">;
export type FriendActivityReply = GameActivity & { accountId: string; personId: string; recentGameCleared?: boolean };

// Only Discord supplies the timestamp. A live title disappearing is not a play-history event.
export function recentDiscordGame(game: GameActivity["recentGame"], now = Date.now()) {
  const name = typeof game?.name === "string" ? game.name.trim() : "";
  if (!game || !name || name.length > 120 || !Number.isSafeInteger(game.at) || game.at <= 0 ||
      game.at > now || now - game.at > 30 * 86400000) return;
  return { name, at: game.at };
}

export function discordSpotlight(face: GameActivity, profile?: FriendActivityReply) {
  const status = face.status === "offline" ? face.status : profile?.status ?? face.status;
  const playing = status !== "offline" ? face.gameName?.trim() || profile?.gameName?.trim() : undefined;
  // An authoritative empty profile withdraws the card. A status-only reply does not.
  const recent = playing || profile?.recentGameCleared ? undefined :
    recentDiscordGame(profile?.recentGame) ?? recentDiscordGame(face.recentGame);
  return { status, playing, recent, title: playing || recent?.name };
}

export function discordWidgetPeople(state: DiscordWidgetState | null) {
  const online = state?.people ?? [];
  if (!state?.accountId || state.requiresLogin) return online;
  // The "online" tab deliberately excludes offline contacts. Restore only roster
  // entries with shared activity, preserving the existing order and DM matches.
  const listed = new Set(online.map(person => person.id));
  const extra = (state.friendsAll ?? state.friendLists?.all ?? []).filter(person =>
    !listed.has(person.id) && person.id !== state.accountId && /^\d{16,20}$/.test(person.id) &&
    !person.bot && !person.blocked && !person.request && !!discordSpotlight(person).title);
  return extra.length ? [...online, ...extra] : online;
}

// A pin identifies a conversation. A presence identifies an account, whose
// display name may differ in the conversation. Only a direct avatar URL
// carries a user ID. Generic avatars, group icons and display names do not.
function avatarOwner(avatar?: string) {
  return /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\/avatars\/(\d{16,20})\//i.exec(avatar ?? "")?.[1];
}

export function discordContacts(conversations: DiscordFriend[], people: DiscordEntry[]) {
  const byDM = new Map(conversations.map(dm => [dm.id, dm]));
  const byOwner = new Map<string, DiscordFriend | null>();
  for (const dm of conversations) {
    const owner = dm.recipientId ?? avatarOwner(dm.avatar);
    if (!owner) continue;
    if (!byOwner.has(owner)) byOwner.set(owner, dm);
    else if (byOwner.get(owner)?.id !== dm.id) byOwner.set(owner, null);
  }
  const peers = new Map<string, DiscordEntry | null>();
  const matches = new Map<string, DiscordFriend>();
  const unique = new Map<string, DiscordEntry>();
  for (const person of people) {
    if (person.bot || person.blocked || person.request || unique.has(person.id)) continue;
    unique.set(person.id, person);
    const owner = /^\d{16,20}$/.test(person.id) ? person.id : avatarOwner(person.avatar);
    const explicit = person.dm ? byDM.get(person.dm) : undefined;
    const claimed = explicit?.recipientId ?? avatarOwner(explicit?.avatar);
    if (owner && claimed && owner !== claimed) continue;
    const match = explicit ?? (owner ? byOwner.get(owner) : undefined);
    if (match) {
      peers.set(match.id, peers.has(match.id) ? null : person);
      matches.set(person.id, match);
    }
  }
  const enrich = (dm: DiscordFriend) => {
    const peer = peers.get(dm.id);
    return peer ? { ...dm, recipientId: dm.recipientId ?? peer.id, status: peer.status ?? dm.status, avatar: peer.avatar ?? dm.avatar,
      gameName: dm.gameName ?? peer.gameName, recentGame: dm.recentGame ?? peer.recentGame } : dm;
  };
  return { people: [...unique.values()], enrich, match: (person: DiscordEntry) => matches.get(person.id) };
}

