// Steam friends for the Control Center widget. Pure logic: no store, no React, so it runs in tests.

export type SteamPresence = "online" | "idle" | "dnd" | "offline";

/** What the backend returns: no SteamID, only a key that is stable for one signed-in account. */
export type SteamFriend = {
  key: string;
  name: string;
  avatar?: string | null;
  status: SteamPresence;
  /** A Steam game the friend plays and does not keep private. */
  appid?: number | null;
  /** Public title from Steam, also available for shortcuts. */
  game?: string | null;
};

/** The few library fields the widget needs. */
export type LibraryEntry = { id: string; name: string; source: string; sourceId: string; hidden?: boolean };

export type FriendView = SteamFriend & {
  playing: boolean;
  /** The friend's game when it is in this library: A opens its details. */
  libraryId?: string;
  /** The game's name, from the library or from Steam; empty when Steam gives no name. */
  title: string;
};

export function libraryGame<T extends LibraryEntry>(games: readonly T[], appid?: number | null) {
  if (!appid || !Number.isSafeInteger(appid)) return;
  const id = String(appid);
  return games.find(game => game.source === "steam" && game.sourceId === id && !game.hidden);
}

export function friendViews(friends: readonly SteamFriend[], games: readonly LibraryEntry[]): FriendView[] {
  return friends.map(friend => {
    const game = libraryGame(games, friend.appid);
    const playing = friend.status !== "offline" && (!!friend.appid || !!friend.game);
    const hidden = !game && friend.appid && friend.game && games.some(entry =>
      entry.source === "steam" && entry.sourceId === String(friend.appid) && entry.hidden);
    const title = playing && !hidden ? game?.name || friend.game || "" : "";
    return { ...friend, playing, libraryId: playing ? game?.id : undefined, title };
  });
}

/** The preview's faces: friends in game, then online, then away and busy. Never offline ones. */
export function onlineFaces(views: readonly FriendView[], limit = 12) {
  return views.filter(view => view.status !== "offline").slice(0, limit);
}

export type FeedState = {
  /** The account snapshot the list belongs to; a different one empties the list. */
  account: unknown;
  friends?: SteamFriend[];
  failed: boolean;
  at: number;
};

// ---- The list of the previous session ----
// Like the Discord widget, the last good list is kept in Aster's own WebView storage so the widget
// opens filled on the next start while Steam answers. It belongs to one account key and is dropped
// when that account signs out or another one signs in.
const PRESENCES = new Set<SteamPresence>(["online", "idle", "dnd", "offline"]);
const MAX_SAVED = 400;

function savedFriend(entry: unknown): SteamFriend | undefined {
  if (!entry || typeof entry !== "object") return;
  const { key, name, avatar, status, appid, game } = entry as Record<string, unknown>;
  if (typeof key !== "string" || !key || typeof name !== "string" || !name.trim()) return;
  if (typeof status !== "string" || !PRESENCES.has(status as SteamPresence)) return;
  return {
    key, name, status: status as SteamPresence,
    avatar: typeof avatar === "string" && avatar.startsWith("https://") ? avatar : null,
    appid: typeof appid === "number" && Number.isSafeInteger(appid) && appid > 0 ? appid : null,
    game: typeof game === "string" && game ? game.slice(0, 80) : null,
  };
}

/** How long a saved «in game» is still worth showing. An older list comes back without the games. */
export const SAVED_GAME_AGE = 10 * 60_000;

/** A short mark of the account's name, so the name itself is not written a second time. */
function ownerMark(user?: string | null) {
  if (!user) return null;
  let mark = 0x811c9dc5;
  for (let index = 0; index < user.length; index++) mark = Math.imul(mark ^ user.charCodeAt(index), 0x01000193);
  return (mark >>> 0).toString(36);
}

/**
 * The saved list, only when it belongs to `account`. Anything unreadable counts as nothing saved.
 * The account key is a local number that a restored profile can repeat for another Steam account:
 * with `owner.user` a list saved under another name is refused too. With `owner.now` a list older
 * than SAVED_GAME_AGE keeps its people and drops what they were playing.
 */
export function readSavedFriends(text: string | null | undefined, account: unknown,
  owner?: { user?: string | null; now?: number }): SteamFriend[] | undefined {
  if (typeof account !== "string" || !account || !text) return;
  try {
    const saved = JSON.parse(text);
    if (saved?.v !== 1 || saved.account !== account || !Array.isArray(saved.friends)) return;
    if (owner && "user" in owner && "user" in saved && saved.user !== ownerMark(owner.user)) return;
    const friends = saved.friends.slice(0, MAX_SAVED).map(savedFriend);
    if (!friends.every(Boolean)) return;
    const age = owner?.now === undefined ? 0 : typeof saved.at === "number" ? owner.now - saved.at : Infinity;
    return age >= 0 && age < SAVED_GAME_AGE ? friends as SteamFriend[]
      : (friends as SteamFriend[]).map(friend => ({ ...friend, appid: null, game: null }));
  } catch { return; }
}

export function savedFriendsText(account: string, friends: readonly SteamFriend[], owner?: { user?: string | null; at?: number }) {
  return JSON.stringify({ v: 1, account, ...(owner ? { user: ownerMark(owner.user), at: owner.at } : {}), friends: friends.slice(0, MAX_SAVED) });
}

type FeedOptions = {
  read: () => Promise<SteamFriend[]>;
  /** A value that changes only when the signed-in account does. */
  account: () => unknown;
  /** The list saved by an earlier session for this account, shown until Steam answers. */
  restore?: (account: unknown) => SteamFriend[] | undefined;
  /** Saves the last good list, or forgets it (`undefined`) once the session has ended. */
  remember?: (account: unknown, friends: SteamFriend[] | undefined) => void;
  connected: () => boolean;
  now: () => number;
  every?: number;
  /** Whether a failed read may keep the last list on screen; a signed-out session never does. */
  keepAfter?: (error: unknown) => boolean;
  /** How long the last good list outlives failed reads, e.g. while Steam restarts. */
  keepFor?: number;
  /** How soon a read is tried again while the last list is kept. */
  retry?: number;
};

/**
 * One shared list for every view of the widget. Steam is asked only while at least one view is
 * on screen, at most once a minute, and the list is dropped as soon as the account changes.
 */
export function createFriendsFeed({
  read, account, connected, now, every = 60_000, keepAfter = () => true, keepFor = 3 * 60_000, retry = 15_000,
  restore = () => undefined, remember = () => {},
}: FeedOptions) {
  const listeners = new Set<() => void>();
  const views = new Map<symbol, () => boolean>();
  // A saved list is shown at once and read again on the first view: it counts as never read.
  const start = (owner: unknown): FeedState => ({ account: owner, friends: restore(owner), failed: false, at: -Infinity });
  let state: FeedState = start(account());
  let pending = false;
  let generation = 0;
  /** When the list on screen was last read successfully. */
  let good: number | undefined;
  const notify = () => listeners.forEach(listener => listener());
  const visible = () => [...views.values()].some(shown => shown());

  function reset() {
    generation++;
    good = undefined;
    state = start(account());
    notify();
  }

  async function refresh(force = false) {
    if (state.account !== account()) reset();
    if (pending || !visible() || !connected()) return;
    if (!force && (state.friends || state.failed) && now() - state.at < every) return;
    const request = ++generation;
    const owner = state.account;
    pending = true;
    try {
      let error: unknown;
      const friends = await read().then(list => Array.isArray(list) ? list : undefined, reason => { error = reason; return undefined; });
      if (request !== generation || owner !== account()) return;
      // A saved list has had no answer yet in this session: the grace period starts with the first
      // failed read, so a Steam that is still starting (or restarting hidden) never empties it.
      if (!friends && state.friends && good === undefined) good = now();
      if (friends) {
        good = now();
        state = { account: owner, friends, failed: false, at: good };
        remember(owner, friends);
      } else if (state.friends && good !== undefined && now() - good < keepFor && keepAfter(error)) {
        // A short absence (Steam restarting, a dropped connection) keeps the last list as it was,
        // with no error and no flicker, and asks again soon.
        state = { ...state, at: now() - every + retry };
        return;
      } else {
        // An ended session, or an absence that lasted: the old contacts go. The saved list stays
        // for the next start unless the session itself has ended.
        if (!keepAfter(error)) remember(owner, undefined);
        state = { account: owner, friends: undefined, failed: true, at: now() };
      }
      notify();
    } finally {
      pending = false;
      // A view that came back while a read it no longer wants was on its way asks again now.
      if (request !== generation && visible()) void refresh();
    }
  }

  return {
    get: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** A view on screen. `shown` is asked before every read: hidden documents read nothing. */
    show(shown: () => boolean) {
      const id = Symbol("view");
      views.set(id, shown);
      void refresh();
      // The list stays for the next view (expanding the widget, reopening the Control Center)
      // and is read again once it is a minute old. An account change still empties it.
      return () => { views.delete(id); };
    },
    refresh,
    reset,
  };
}
