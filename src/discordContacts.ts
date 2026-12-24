import type { DiscordEntry, DiscordFriend, DiscordStatus, DiscordWidgetState } from "./discord";

type GameActivity = Pick<DiscordEntry, "gameName" | "gameSince" | "gamePlatform" | "gameIcon" | "recentGame" | "status">;
export type FriendActivityReply = GameActivity & { accountId: string; personId: string; recentGameCleared?: boolean };

const SNOWFLAKE = /^\d{16,20}$/;
// Discord's application icons only; anything else is dropped rather than shown.
const ICON = /^https:\/\/cdn\.discordapp\.com\/app-icons\/\d{16,20}\/[a-f0-9]{32}\.png\?size=64$/i;
const gameIconOf = (icon?: string) => typeof icon === "string" && ICON.test(icon) ? icon : undefined;

// Only Discord supplies the timestamp. A live title disappearing is not a play-history event.
export function recentDiscordGame(game: GameActivity["recentGame"], now = Date.now()) {
  const name = typeof game?.name === "string" ? game.name.trim() : "";
  if (!game || !name || name.length > 120 || !Number.isSafeInteger(game.at) || game.at <= 0 ||
      game.at > now || now - game.at > 30 * 86400000) return;
  const icon = gameIconOf(game.icon);
  return icon ? { name, at: game.at, icon } : { name, at: game.at };
}

/** When a live session began, only if Discord gave a plausible start (never in the future, under a week). */
export function discordGameSince(since: number | undefined, now = Date.now()) {
  return typeof since === "number" && Number.isSafeInteger(since) && since > 0 && since <= now + 60000 && now - since < 7 * 86400000
    ? Math.min(since, now) : undefined;
}

export function discordSpotlight(face: GameActivity, profile?: FriendActivityReply) {
  // A matching profile is read after the roster. A newly online friend
  // can already be playing while the directory still says offline.
  const status = profile?.status ?? face.status;
  const fromProfile = status !== "offline" && !!profile?.gameName?.trim();
  const live = fromProfile ? profile : status !== "offline" && face.status !== "offline" && face.gameName?.trim() ? face : undefined;
  const playing = live?.gameName?.trim() || undefined;
  // An authoritative empty profile withdraws the card. A status-only reply does not.
  const recent = playing || profile?.recentGameCleared ? undefined :
    recentDiscordGame(profile?.recentGame) ?? recentDiscordGame(face.recentGame);
  return { status, playing, recent, title: playing || recent?.name,
    since: playing ? discordGameSince(live?.gameSince) : undefined,
    platform: playing ? live?.gamePlatform : undefined,
    icon: playing ? gameIconOf(live?.gameIcon) : recent?.icon };
}

export function discordWidgetPeople(state: DiscordWidgetState | null) {
  const online = state?.people ?? [];
  if (!state?.accountId || state.requiresLogin) return online;
  // The "online" tab deliberately excludes offline contacts. Restore only roster
  // entries with shared activity, preserving the existing order and DM matches.
  const listed = new Set(online.map(person => person.id));
  const extra = (state.friendsAll ?? state.friendLists?.all ?? []).filter(person =>
    !listed.has(person.id) && person.id !== state.accountId && SNOWFLAKE.test(person.id) &&
    !person.bot && !person.blocked && !person.request && !!discordSpotlight(person).title);
  return extra.length ? [...online, ...extra] : online;
}

// A pin identifies a conversation. A presence identifies an account, whose
// display name may differ in the conversation. Only a direct avatar URL
// carries a user ID. Generic avatars, group icons and display names do not.
function avatarOwner(avatar?: string) {
  return /^https:\/\/(?:cdn\.discordapp\.com|media\.discordapp\.net)\/avatars\/(\d{16,20})\//i.exec(avatar ?? "")?.[1];
}
/** Discord's generic avatar: shared by many accounts, so it never outranks a personal one. */
const genericAvatar = (avatar?: string) => !avatar || /\/embed\/avatars\//.test(avatar);
const betterAvatar = (first?: string, second?: string) => genericAvatar(first) && !genericAvatar(second) ? second : first ?? second;

/** `owners` are the client's own conversation → friend pairs; a pinned conversation Discord has not drawn still has its friend. */
export function discordContacts(conversations: DiscordFriend[], people: DiscordEntry[], owners?: Record<string, string>) {
  const ownerOf = (dm?: DiscordFriend) => {
    if (!dm) return;
    const listed = owners?.[dm.id];
    return dm.recipientId ?? (listed && SNOWFLAKE.test(listed) ? listed : undefined) ?? avatarOwner(dm.avatar);
  };
  const byDM = new Map(conversations.map(dm => [dm.id, dm]));
  const byOwner = new Map<string, DiscordFriend | null>();
  for (const dm of conversations) {
    const owner = ownerOf(dm);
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
    const owner = SNOWFLAKE.test(person.id) ? person.id : avatarOwner(person.avatar);
    const explicit = person.dm ? byDM.get(person.dm) : undefined;
    const claimed = ownerOf(explicit);
    if (owner && claimed && owner !== claimed) continue;
    const match = explicit ?? (owner ? byOwner.get(owner) : undefined);
    if (match) {
      peers.set(match.id, peers.has(match.id) ? null : person);
      matches.set(person.id, match);
    }
  }
  const enrich = (dm: DiscordFriend): DiscordFriend => {
    const peer = peers.get(dm.id);
    const owner = ownerOf(dm);
    const recipientId = dm.recipientId ?? peer?.id ?? (!dm.bot && owner && byOwner.get(owner) === dm ? owner : undefined);
    if (!peer) return recipientId && !dm.recipientId ? { ...dm, recipientId } : dm;
    const game = dm.gameName ? dm : peer.gameName ? peer : undefined;
    return { ...dm, recipientId, status: peer.status ?? dm.status, avatar: betterAvatar(peer.avatar, dm.avatar),
      gameName: game?.gameName, gameSince: game?.gameSince, gamePlatform: game?.gamePlatform, gameIcon: game?.gameIcon,
      recentGame: dm.recentGame ?? peer.recentGame };
  };
  return { people: [...unique.values()], enrich, match: (person: DiscordEntry) => matches.get(person.id) };
}

export type DiscordFaceLike = { key: string; name: string; avatar?: string; status?: DiscordStatus; detail?: string; unread?: number;
  pinned?: boolean; dm?: string; person?: string; gameName?: string; gameSince?: number; gamePlatform?: "xbox" | "playstation";
  gameIcon?: string; recentGame?: { name: string; at: number; icon?: string } };

const presenceRank = (status?: DiscordStatus) => status === undefined ? 0 : status === "offline" ? 1 : 2;

/** One face per Discord account. Entries for the same user ID (a pinned conversation and the friend's
    presence, say) become one: the first keeps its place and key, the pin, the personal avatar, the
    freshest presence and the game are taken from whichever entry has them. Entries without a user ID
    are left alone: a name or a generic avatar never proves two entries are the same person. */
export function mergeDiscordFaces<T extends DiscordFaceLike>(faces: readonly T[]): T[] {
  const at = new Map<string, number>();
  const out: T[] = [];
  for (const face of faces) {
    const id = face.person && SNOWFLAKE.test(face.person) ? face.person : undefined;
    const index = id ? at.get(id) : undefined;
    if (index === undefined) {
      if (id) at.set(id, out.length);
      out.push(face);
      continue;
    }
    const first = out[index];
    const game = first.gameName ? first : face.gameName ? face : undefined;
    const recent = [first.recentGame, face.recentGame].filter(Boolean).sort((a, b) => b!.at - a!.at)[0];
    out[index] = { ...first, pinned: first.pinned || face.pinned || undefined, dm: first.dm ?? face.dm,
      avatar: betterAvatar(first.avatar, face.avatar),
      status: presenceRank(face.status) > presenceRank(first.status) ? face.status : first.status,
      detail: first.detail ?? face.detail,
      unread: Math.max(first.unread ?? 0, face.unread ?? 0) || undefined,
      gameName: game?.gameName, gameSince: game?.gameSince, gamePlatform: game?.gamePlatform, gameIcon: game?.gameIcon,
      recentGame: game ? undefined : recent };
  }
  return out;
}

/** «25 min», «1 h 40 min»: how long a live session has been running. */
export function discordElapsed(since: number, now = Date.now()) {
  const minutes = Math.max(1, Math.floor((now - since) / 60000));
  const hours = Math.floor(minutes / 60);
  return hours ? { hours, minutes: minutes % 60 } : { hours: 0, minutes };
}
